// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! The interpreter: building one, running it, calling into it.

use core::cell::{Cell, RefCell};
use core::ffi::{CStr, c_char, c_int, c_void};
use core::ops::ControlFlow;
use core::ptr::NonNull;
use std::collections::HashMap;
use std::ffi::CString;
use std::fmt;
use std::panic::resume_unwind;
use std::rc::{Rc, Weak};

use rumka_sys as ffi;

use crate::callback::{
    HookEntry, HookInfo, HostEntry, HostFunction, IntoContextFunction, IntoHostFunction, hook,
};
use crate::convert::{FromUmka, IntoArgs};
use crate::error::{Error, ErrorKind, Frame, Location, Result, Warning, counted};
use crate::frame::Frame as CallFrame;
use crate::function::Function;
use crate::host::{Failure, Owned};
use crate::slot;
use crate::types::{Kind, TypeRef};
use crate::value::{Budget, ValueMut, ValueRef, check_text_length};

/// The Umka stack of each fiber, in slots of 8 bytes, unless the builder says
/// otherwise. The same as Umka's own command.
const STACK_SLOTS: u32 = 1 << 20;
const MIN_STACK_SLOTS: u32 = 1 << 12;
const MAX_STACK_SLOTS: u32 = 1 << 24;

/// How many entries of the call stack are kept.
const STACK_DEPTH: usize = 64;

/// The longest path Umka holds, current folder included.
const MAX_PATH: usize = 254;

/// The C interpreter, freed on drop.
struct Handle(NonNull<ffi::Umka>);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the interpreter is freed once, and nothing is running in it: a
        // running call holds the `Rc` that owns this.
        unsafe { ffi::rumka_free(self.0.as_ptr()) };
    }
}

/// Turns the paths Umka reports, which are absolute, back into the names they
/// were given by.
#[derive(Default)]
pub(crate) struct Paths {
    folder: String,
    names: Vec<(String, String)>,
}

impl Paths {
    pub(crate) fn show<'a>(&'a self, path: &'a str) -> &'a str {
        if let Some((_, given)) = self.names.iter().find(|(full, _)| full == path) {
            return given;
        }
        match path.strip_prefix(&self.folder) {
            Some(rest) if !self.folder.is_empty() && !rest.is_empty() => rest,
            _ => path,
        }
    }
}

/// The state of an interpreter. `Interpreter` owns it; a running call holds it.
pub(crate) struct Inner {
    // The order of the first three matters: the C interpreter goes before what it
    // holds pointers to.
    umka: Handle,
    hosts: Vec<Owned<HostEntry>>,
    hook: Option<Owned<HookEntry>>,
    this: Weak<Inner>,
    pub(crate) paths: Paths,
    warnings: Vec<Warning>,
    // What the compiler itself keeps pinned: the data of constant arrays.
    compiler_pins: usize,
    // Non-zero while a value is converted or a hook runs, when Umka code must
    // not run: the collector does not see what the host is holding.
    lock: Cell<u32>,
    failure: RefCell<Option<Failure>>,
    cause: RefCell<Option<Error>>,
    interrupted: Cell<bool>,
    layouts: RefCell<HashMap<*const ffi::UmkaType, *const c_void>>,
    pointers: RefCell<HashMap<c_int, *const ffi::UmkaType>>,
}

pub(crate) struct Lock<'a>(&'a Cell<u32>);

impl Drop for Lock<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

/// Keeps a value of the interpreter's heap alive until dropped.
struct Pinned<'a> {
    inner: &'a Inner,
    value: *mut c_void,
}

impl Drop for Pinned<'_> {
    fn drop(&mut self) {
        // SAFETY: the value was pinned when this was made.
        unsafe { ffi::rumka_dec_ref(self.inner.umka(), self.value) };
    }
}

/// The frame of a call has no room where the layout puts a parameter.
fn outside() -> Error {
    Error::refused("the parameters do not fit their layout")
}

/// An error or warning as Umka holds it.
struct Report {
    file: String,
    function: String,
    line: u32,
    column: u32,
    code: c_int,
    message: String,
}

impl Report {
    /// # Safety
    ///
    /// `report` is null or an error record of a live interpreter.
    unsafe fn read(report: *const ffi::UmkaError) -> Report {
        // SAFETY: by the caller.
        let Some(report) = (unsafe { report.as_ref() }) else {
            return Report {
                file: String::new(),
                function: String::new(),
                line: 0,
                column: 0,
                code: 0,
                message: "Umka reported no error".to_owned(),
            };
        };
        let text = |text: *const c_char| {
            if text.is_null() {
                return String::new();
            }
            // SAFETY: the strings of a record are NUL-terminated and live as long
            // as the interpreter.
            unsafe { CStr::from_ptr(text) }
                .to_string_lossy()
                .into_owned()
        };
        Report {
            file: text(report.fileName),
            function: text(report.fnName),
            line: u32::try_from(report.line).unwrap_or(0),
            column: u32::try_from(report.pos).unwrap_or(0),
            code: report.code,
            message: text(report.msg),
        }
    }

    fn location(&self, paths: &Paths, column: bool) -> Option<Location> {
        if self.file.is_empty() {
            return None;
        }
        Some(Location {
            file: paths.show(&self.file).to_owned(),
            line: self.line,
            column: column.then_some(self.column),
            function: named(&self.function),
        })
    }
}

fn named(function: &str) -> Option<String> {
    (!function.is_empty() && function != "<unknown>").then(|| function.to_owned())
}

/// The last error of the interpreter, as a compile error.
///
/// # Safety
///
/// `umka` is a live interpreter.
unsafe fn compile_error(umka: *mut ffi::Umka, paths: &Paths) -> Error {
    // SAFETY: by the caller.
    let report = unsafe { Report::read(ffi::umkaGetError(umka)) };
    let location = report.location(paths, true);
    Error::new(ErrorKind::Compile, report.message).with_location(location, Vec::new())
}

fn frame_buffer() -> [ffi::RumkaFrame; STACK_DEPTH] {
    [ffi::RumkaFrame {
        fileName: core::ptr::null(),
        fnName: core::ptr::null(),
        line: 0,
    }; STACK_DEPTH]
}

const CAPACITY: c_int = 64;
const _: () = assert!(STACK_DEPTH == CAPACITY as usize);

impl Inner {
    pub(crate) fn umka(&self) -> *mut ffi::Umka {
        self.umka.0.as_ptr()
    }

    pub(crate) fn weak(&self) -> Weak<Inner> {
        self.this.clone()
    }

    /// Stops calls into Umka until the guard is dropped.
    pub(crate) fn converting(&self) -> Lock<'_> {
        self.lock.set(self.lock.get() + 1);
        Lock(&self.lock)
    }

    pub(crate) fn interrupt(&self) {
        self.interrupted.set(true);
    }

    /// Keeps what a callback failed with until Umka has returned. A panic is
    /// never dropped for an error.
    pub(crate) fn record(&self, failure: Failure) {
        let mut slot = self.failure.borrow_mut();
        match (&*slot, &failure) {
            (None, _) | (Some(Failure::Error(_)), Failure::Panic(_)) => *slot = Some(failure),
            _ => {}
        }
    }

    pub(crate) fn memory_usage(&self) -> usize {
        // SAFETY: the interpreter is alive.
        usize::try_from(unsafe { ffi::rumka_memory_usage(self.umka()) }).unwrap_or(0)
    }

    fn frames(&self, frames: &[ffi::RumkaFrame]) -> Vec<Frame> {
        frames
            .iter()
            .map(|frame| {
                let text = |text: *const c_char| {
                    if text.is_null() {
                        return "";
                    }
                    // SAFETY: the names of a frame are NUL-terminated strings of
                    // the compiled program.
                    unsafe { CStr::from_ptr(text) }.to_str().unwrap_or("?")
                };
                Frame {
                    file: self.paths.show(text(frame.fileName)).to_owned(),
                    function: text(frame.fnName).to_owned(),
                    line: u32::try_from(frame.line).unwrap_or(0),
                }
            })
            .collect()
    }

    /// The call stack of the running program.
    pub(crate) fn stack(&self) -> Vec<Frame> {
        let mut frames = frame_buffer();
        // SAFETY: the buffer holds `CAPACITY` frames.
        let count = unsafe { ffi::rumka_stack(self.umka(), frames.as_mut_ptr(), CAPACITY) };
        self.frames(&frames[..usize::try_from(count).unwrap_or(0).min(STACK_DEPTH)])
    }

    fn terminated(&self) -> Error {
        let message = match &*self.cause.borrow() {
            Some(cause) => format!("the interpreter has terminated after: {cause}"),
            None => "the interpreter has terminated".to_owned(),
        };
        Error::new(ErrorKind::Terminated, message)
    }

    fn alive(&self) -> bool {
        // SAFETY: the interpreter is alive as a C object.
        unsafe { ffi::rumka_alive(self.umka()) }
    }

    fn ready(&self) -> Result<()> {
        if self.lock.get() > 0 {
            return Err(Error::refused(
                "cannot call into the interpreter from a hook or while a value is converted",
            ));
        }
        if !self.alive() {
            return Err(self.terminated());
        }
        Ok(())
    }

    /// What Umka reported for a run that failed.
    fn runtime_error(&self, exit: bool, stack: Vec<Frame>) -> Error {
        // SAFETY: the record belongs to the live interpreter.
        let report = unsafe { Report::read(ffi::umkaGetError(self.umka())) };
        let location = report.location(&self.paths, false);
        let kind = if self.interrupted.get() {
            ErrorKind::Interrupted
        } else if exit {
            ErrorKind::Exit
        } else {
            ErrorKind::Runtime
        };
        let code = report.code;
        let error = Error::new(kind, report.message).with_location(location, stack);
        if exit {
            error.with_exit_code(code)
        } else {
            error
        }
    }

    /// The error of an operation of the host that Umka failed, such as running
    /// out of memory. The interpreter has terminated.
    pub(crate) fn fatal(&self) -> Error {
        let error = self.runtime_error(false, self.stack());
        self.cause.borrow_mut().get_or_insert_with(|| error.clone());
        error
    }

    /// Reports how a call into Umka ended, and passes on the panic of a host
    /// function.
    fn conclude(&self, status: c_int, frames: &[ffi::RumkaFrame]) -> Result<()> {
        match status {
            ffi::RUMKA_OK => Ok(()),
            ffi::RUMKA_DEAD => Err(self.terminated()),
            ffi::RUMKA_IN_FIBER => Err(Error::refused(
                "a fiber other than the main one is running, which cannot be called into",
            )),
            ffi::RUMKA_NO_STACK => Err(Error::refused(
                "there is no room on the Umka stack for the arguments",
            )),
            _ => {
                // Taken first: the cell must be free when a panic resumes.
                let failure = self.failure.borrow_mut().take();
                match failure {
                    Some(Failure::Error(error)) => {
                        self.cause.borrow_mut().get_or_insert_with(|| error.clone());
                        Err(error)
                    }
                    Some(Failure::Panic(payload)) => {
                        self.cause.borrow_mut().get_or_insert_with(|| {
                            Error::new(ErrorKind::Host, "a host function panicked")
                        });
                        resume_unwind(payload)
                    }
                    None => {
                        if let Some(cause) = self.cause.borrow().clone() {
                            return Err(cause);
                        }
                        let error =
                            self.runtime_error(status == ffi::RUMKA_EXIT, self.frames(frames));
                        *self.cause.borrow_mut() = Some(error.clone());
                        Err(error)
                    }
                }
            }
        }
    }

    fn run(&self) -> Result<()> {
        self.ready()?;
        let mut frames = frame_buffer();
        let mut count: c_int = 0;
        // SAFETY: the program is compiled; the buffer holds `CAPACITY` frames.
        let status =
            unsafe { ffi::rumka_run(self.umka(), frames.as_mut_ptr(), CAPACITY, &raw mut count) };
        let count = usize::try_from(count).unwrap_or(0).min(STACK_DEPTH);
        self.conclude(status, &frames[..count])
    }

    fn layout(&self, function: TypeRef<'_>) -> Result<*const c_void> {
        if let Some(&layout) = self.layouts.borrow().get(&function.raw()) {
            return Ok(layout);
        }
        // SAFETY: a function type of this interpreter; the shim contains errors.
        let layout = unsafe { ffi::rumka_layout(self.umka(), function.raw()) };
        if layout.is_null() {
            return Err(self.fatal());
        }
        self.layouts.borrow_mut().insert(function.raw(), layout);
        Ok(layout)
    }

    /// The type of a scalar that an `any` may hold, and the pointer type to it.
    pub(crate) fn boxable(&self, kind: Kind) -> Result<(TypeRef<'_>, TypeRef<'_>)> {
        let code = match kind {
            Kind::Int8 => ffi::RUMKA_KIND_INT8,
            Kind::Int16 => ffi::RUMKA_KIND_INT16,
            Kind::Int32 => ffi::RUMKA_KIND_INT32,
            Kind::Int => ffi::RUMKA_KIND_INT,
            Kind::UInt8 => ffi::RUMKA_KIND_UINT8,
            Kind::UInt16 => ffi::RUMKA_KIND_UINT16,
            Kind::UInt32 => ffi::RUMKA_KIND_UINT32,
            Kind::UInt => ffi::RUMKA_KIND_UINT,
            Kind::Bool => ffi::RUMKA_KIND_BOOL,
            Kind::Char => ffi::RUMKA_KIND_CHAR,
            Kind::Real32 => ffi::RUMKA_KIND_REAL32,
            Kind::Real => ffi::RUMKA_KIND_REAL,
            Kind::Str => ffi::RUMKA_KIND_STR,
            _ => return Err(Error::conversion("this type cannot be put into an any")),
        };
        // SAFETY: the types live as long as the interpreter, which is borrowed.
        let ty = unsafe { TypeRef::new(ffi::rumka_scalar_type(self.umka(), code), self) };
        let ty = ty.ok_or_else(|| Error::conversion("this type cannot be put into an any"))?;
        // Each request adds a type to the compiler's list, so it is made once.
        let cached = self.pointers.borrow().get(&code).copied();
        let pointer = if let Some(pointer) = cached {
            pointer
        } else {
            // SAFETY: a type of this interpreter; the shim contains errors.
            let pointer = unsafe { ffi::rumka_pointer_to(self.umka(), ty.raw()) };
            if pointer.is_null() {
                return Err(self.fatal());
            }
            self.pointers.borrow_mut().insert(code, pointer);
            pointer
        };
        // SAFETY: as above.
        let pointer = unsafe { TypeRef::new(pointer, self) }.ok_or_else(|| self.fatal())?;
        Ok((ty, pointer))
    }

    pub(crate) fn call<R: FromUmka>(&self, function: &Function, args: &impl IntoArgs) -> Result<R> {
        self.ready()?;
        // SAFETY: the type of a function of this interpreter.
        let ty = unsafe { TypeRef::new(function.ty, self) };
        let ty = ty.ok_or_else(|| Error::refused("the function has no type"))?;
        let params = ty.parameters();
        let name = function.name().unwrap_or("the function");
        if args.arity() != params.len() {
            return Err(Error::conversion(format!(
                "{name} takes {}, not {}",
                counted(params.len(), "argument"),
                args.arity()
            )));
        }
        let result_type = ty
            .result()
            .ok_or_else(|| Error::refused("the function has no result type"))?;
        if !R::accepts(result_type) {
            return Err(Error::conversion(format!(
                "{name} returns {result_type}, which cannot be read as {}",
                core::any::type_name::<R>()
            )));
        }

        let layout = self.layout(ty)?;
        // SAFETY: `layout` is the parameter layout of this function type.
        let (slots, upvalue_slot) = unsafe {
            (
                ffi::rumka_layout_param_slots(layout),
                ffi::rumka_layout_upvalue_slot(layout),
            )
        };
        let mut frame = CallFrame::new(usize::try_from(slots).unwrap_or(0));
        let frame_params = frame.params().cast::<ffi::UmkaStackSlot>();
        let upvalue = usize::try_from(upvalue_slot)
            .ok()
            .and_then(|slot| frame.at(slot, 2 * slot::SLOT))
            .ok_or_else(outside)?;
        // SAFETY: the frame has a header for the layout, and two slots for the
        // upvalues, which are an `any`.
        unsafe {
            ffi::rumka_set_layout(frame_params, layout);
            ffi::rumka_any_set(upvalue.cast(), function.upvalue, function.upvalue_type);
        }

        let budget = Budget::new();
        // SAFETY: `layout` is of this function type, and the frame was made for
        // it.
        unsafe { self.write_args(&mut frame, &params, layout, args, name, &budget) }?;

        let mut result = ffi::UmkaStackSlot { intVal: 0 };
        let storage = if result_type.is_structured() {
            // SAFETY: a type of this interpreter; the shim contains errors.
            let value = unsafe { ffi::rumka_make_value(self.umka(), result_type.raw()) };
            // SAFETY: as above.
            if value.is_null() || !unsafe { ffi::rumka_inc_ref(self.umka(), value) } {
                return Err(self.fatal());
            }
            result.ptrVal = value;
            Some(Pinned { inner: self, value })
        } else {
            None
        };

        let mut context = ffi::UmkaFuncContext {
            entryOffset: function.entry,
            params: frame_params,
            result: &raw mut result,
        };
        let mut frames = frame_buffer();
        let mut count: c_int = 0;
        // SAFETY: the context describes this function: its entry point, a frame
        // with its layout and arguments, and room for its result. The frame and
        // the result outlive the call.
        let status = unsafe {
            ffi::rumka_call(
                self.umka(),
                &raw mut context,
                frames.as_mut_ptr(),
                CAPACITY,
                &raw mut count,
            )
        };
        let count = usize::try_from(count).unwrap_or(0).min(STACK_DEPTH);
        self.conclude(status, &frames[..count])?;

        let _converting = self.converting();
        let mut memory = [0_u64; 1];
        let at: *const u8 = if let Some(storage) = &storage {
            storage.value.cast()
        } else {
            if let Some(scalar) = result_type.scalar() {
                // SAFETY: `result` and `memory` are one slot each.
                unsafe {
                    slot::narrow(
                        (&raw const result).cast(),
                        scalar,
                        memory.as_mut_ptr().cast(),
                    );
                }
            }
            memory.as_ptr().cast()
        };
        // SAFETY: the result of the call in its memory form, pinned if it is in
        // the heap; no Umka code runs while the lock is held.
        R::from_umka(unsafe { ValueRef::new(result_type, at, &budget) })
    }

    /// Writes the arguments of a call into its frame.
    ///
    /// # Safety
    ///
    /// `layout` is the parameter layout of the function type whose parameters are
    /// `params`, and `frame` has its number of slots.
    unsafe fn write_args(
        &self,
        frame: &mut CallFrame,
        params: &[TypeRef<'_>],
        layout: *const c_void,
        args: &impl IntoArgs,
        name: &str,
        budget: &Budget,
    ) -> Result<()> {
        let _converting = self.converting();
        for (index, param) in params.iter().enumerate() {
            // SAFETY: by the caller, the function has the parameter.
            let slot = unsafe {
                ffi::rumka_layout_param_slot(layout, i32::try_from(index).unwrap_or(i32::MAX))
            };
            let at = usize::try_from(slot)
                .ok()
                .and_then(|slot| frame.at(slot, param.size()))
                .ok_or_else(outside)?;
            // SAFETY: zeroed room for a value of this type; no Umka code runs
            // before it is on the Umka stack, which is scanned.
            let mut target = unsafe { ValueMut::new(*param, at, budget) };
            args.write_arg(index, &mut target).map_err(|error| {
                Error::conversion(format!(
                    "argument {} of {name}: {}",
                    index + 1,
                    error.message()
                ))
            })?;
        }
        Ok(())
    }

    pub(crate) fn find(&self, module: Option<&str>, name: &str) -> Result<Function> {
        let missing = || {
            let place = module
                .map(|module| format!(" in {module}"))
                .unwrap_or_default();
            Error::new(
                ErrorKind::NotFound,
                format!("there is no function `{name}`{place}"),
            )
        };
        let text = CString::new(name).map_err(|_| missing())?;
        let module_text = module
            .map(CString::new)
            .transpose()
            .map_err(|_| missing())?;
        let mut entry = 0_i64;
        // SAFETY: both names are NUL-terminated and `entry` is writable.
        let ty = unsafe {
            ffi::rumka_find_function(
                self.umka(),
                module_text
                    .as_ref()
                    .map_or(core::ptr::null(), |m| m.as_ptr()),
                text.as_ptr(),
                &raw mut entry,
            )
        };
        // SAFETY: a type of this interpreter.
        let ty = unsafe { TypeRef::new(ty, self) }.ok_or_else(missing)?;
        // SAFETY: a top-level function: its entry point and no captured values.
        Ok(unsafe {
            Function::new(
                ty,
                entry,
                core::ptr::null_mut(),
                core::ptr::null(),
                Some(Rc::from(name)),
            )
        })
    }

    /// Checks each host function against the prototype the program declared.
    fn check_hosts(&self) -> Result<()> {
        for entry in &self.hosts {
            let Ok(name) = CString::new(entry.name.as_str()) else {
                continue;
            };
            // SAFETY: the program is compiled and the name is NUL-terminated.
            if !unsafe { ffi::rumka_host_used(self.umka(), name.as_ptr()) } {
                continue;
            }
            let mut file: *const c_char = core::ptr::null();
            let mut line: c_int = 0;
            // SAFETY: as above, and the out pointers are writable.
            let ty = unsafe {
                ffi::rumka_find_prototype(self.umka(), name.as_ptr(), &raw mut file, &raw mut line)
            };
            // SAFETY: a type of this interpreter.
            let ty = unsafe { TypeRef::new(ty, self) };
            let unchecked = || {
                Error::new(
                    ErrorKind::Compile,
                    format!("cannot check the prototype of `{}`", entry.name),
                )
            };
            let ty = ty.ok_or_else(unchecked)?;
            let params = ty.parameters();
            let result = ty.result().ok_or_else(unchecked)?;
            entry.check(&params, result).map_err(|why| {
                let location = (!file.is_null()).then(|| {
                    // SAFETY: a NUL-terminated name of the compiler.
                    let file = unsafe { CStr::from_ptr(file) }.to_string_lossy();
                    Location {
                        file: self.paths.show(&file).to_owned(),
                        line: u32::try_from(line).unwrap_or(0),
                        column: None,
                        function: None,
                    }
                });
                Error::new(
                    ErrorKind::Compile,
                    format!(
                        "the prototype of host function `{}` does not fit: {why}",
                        entry.name
                    ),
                )
                .with_location(location, Vec::new())
            })?;
            let _ = entry
                .types
                .set(params.iter().map(|param| param.raw()).collect());
        }
        Ok(())
    }
}

thread_local! {
    /// The warnings of the compilation running on this thread.
    static WARNINGS: RefCell<Vec<Report>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "C" fn warning(report: *mut ffi::UmkaError) {
    // SAFETY: Umka passes a record of the interpreter that is compiling.
    let report = unsafe { Report::read(report) };
    // Nothing here may panic: C is above.
    let _ = WARNINGS.try_with(|warnings| {
        if let Ok(mut warnings) = warnings.try_borrow_mut() {
            warnings.push(report);
        }
    });
}

fn path_text(what: &str, path: &str, folder_len: usize) -> Result<CString> {
    let absolute = std::path::Path::new(path).is_absolute() || path.starts_with('/');
    let length = path.len() + if absolute { 0 } else { folder_len + 1 };
    if path.is_empty() {
        return Err(Error::refused(format!("the name of {what} is empty")));
    }
    if length > MAX_PATH {
        return Err(Error::refused(format!(
            "the path of {what} is longer than the {MAX_PATH} bytes Umka holds"
        )));
    }
    text(what, path)
}

fn text(what: &str, value: &str) -> Result<CString> {
    check_text_length(value.len())
        .map_err(|_| Error::refused(format!("{what} is longer than 1 GiB")))?;
    CString::new(value).map_err(|_| Error::refused(format!("{what} holds a NUL character")))
}

fn is_identifier(name: &str) -> bool {
    name.len() <= 255
        && name
            .bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit()))
        && !name.is_empty()
}

/// Sets up an [`Interpreter`]: what the program may do and what the host gives it.
///
/// ```
/// use rumka::Interpreter;
///
/// let interpreter = Interpreter::builder()
///     .module("greeting.um", "fn word*(): str { return \"hello\" }")
///     .register("shout", |text: String| text.to_uppercase())
///     .compile(
///         "main.um",
///         r#"
///         import "greeting.um"
///         fn shout(text: str): str
///         fn greet*(name: str): str { return shout(greeting::word()) + " " + name }
///         "#,
///     )?;
/// let greeting: String = interpreter.call("greet", ("you",))?;
/// assert_eq!(greeting, "HELLO you");
/// # Ok::<(), rumka::Error>(())
/// ```
#[must_use]
pub struct Builder {
    stack_size: u32,
    args: Vec<String>,
    file_system: bool,
    native_modules: bool,
    modules: Vec<(String, String)>,
    hosts: Vec<(String, HostFunction)>,
    hook: Option<crate::callback::Hook>,
}

impl Default for Builder {
    fn default() -> Self {
        Builder {
            stack_size: STACK_SLOTS,
            args: Vec::new(),
            file_system: false,
            native_modules: false,
            modules: Vec::new(),
            hosts: Vec::new(),
            hook: None,
        }
    }
}

impl fmt::Debug for Builder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Builder")
            .field("stack_size", &self.stack_size)
            .field("args", &self.args)
            .field("file_system", &self.file_system)
            .field("native_modules", &self.native_modules)
            .finish_non_exhaustive()
    }
}

impl Builder {
    /// A builder with the file system and native modules off.
    pub fn new() -> Self {
        Builder::default()
    }

    /// The Umka stack of each fiber, in slots of 8 bytes: 4096 to 16 777 216,
    /// 1 048 576 by default. A program that needs more stops with
    /// "Stack overflow".
    pub fn stack_size(mut self, slots: u32) -> Self {
        self.stack_size = slots;
        self
    }

    /// The command-line arguments `std::argv` gives, the first being the name of
    /// the program by convention. None by default.
    pub fn args(mut self, args: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.args = args.into_iter().map(Into::into).collect();
        self
    }

    /// Lets the program reach outside: files, `std::system`, `std::getenv` and
    /// `import` of `.um` files from disk. Off by default.
    ///
    /// This switch is not a security boundary; see the
    /// [crate documentation](crate#untrusted-programs).
    pub fn file_system(mut self, enabled: bool) -> Self {
        self.file_system = enabled;
        self
    }

    /// Lets `import` load native modules (`.umi` libraries). Off by default.
    ///
    /// # Safety
    ///
    /// A native module is machine code that runs with the rights of the host.
    /// Umka 2.0 opens `<module>_<system>.umi` and `<module>.umi` beside every
    /// module as it is added, the main program and `std.um` included, whether or
    /// not the module declares a native function, and a library's initializers
    /// run when it is opened. The libraries of the standard modules are looked
    /// for in the current folder. So every `.umi` in the current folder, and
    /// beside every module the programs can import, must be sound.
    pub unsafe fn native_modules(mut self, enabled: bool) -> Self {
        self.native_modules = enabled;
        self
    }

    /// Adds a module from a string. `name` is a path, relative to the current
    /// folder or absolute.
    ///
    /// An `import` finds it when the imported path, taken relative to the
    /// current folder (not to the folder of the importing file, as for a module
    /// on disk), is `name`.
    pub fn module(mut self, name: impl Into<String>, source: impl Into<String>) -> Self {
        self.modules.push((name.into(), source.into()));
        self
    }

    /// Gives the program a Rust function or closure.
    ///
    /// The program declares it with a prototype, `fn name(a: int): str`, in a
    /// module given as a string (the main one or one added with
    /// [`module`](Self::module)). [`compile`](Self::compile) checks the
    /// prototype against the types of `function` and fails when they differ.
    ///
    /// A panic in `function` stops the program and continues in the host once
    /// Umka has returned.
    pub fn register<Args>(
        mut self,
        name: impl Into<String>,
        function: impl IntoHostFunction<Args>,
    ) -> Self {
        self.hosts
            .push((name.into(), function.into_host_function()));
        self
    }

    /// Like [`register`](Self::register), for a function that takes the
    /// [`Context`](crate::Context) of the call first, with which it can ask where
    /// it was called from and call back into the program.
    pub fn register_with_context<Args>(
        mut self,
        name: impl Into<String>,
        function: impl IntoContextFunction<Args>,
    ) -> Self {
        self.hosts
            .push((name.into(), function.into_host_function()));
        self
    }

    /// Calls `hook` when a function is entered or about to return and when a
    /// fiber is resumed. Returning `Break` stops the program.
    ///
    /// This is the only way Umka gives a host to interrupt a program, and it is
    /// partial: **a loop that calls no function never reaches the hook**. A host
    /// that must bound the time of any program has to run it in a process it can
    /// kill. The hook cannot call into the interpreter.
    pub fn hook(mut self, hook: impl Fn(&HookInfo<'_>) -> ControlFlow<()> + 'static) -> Self {
        self.hook = Some(Box::new(hook));
        self
    }

    /// Compiles `source`, named `file_name` in errors. Nothing of the program
    /// runs yet.
    ///
    /// # Errors
    ///
    /// Compile errors, a host function whose prototype does not fit, and inputs
    /// Umka cannot take, such as a NUL character.
    pub fn compile(self, file_name: &str, source: &str) -> Result<Interpreter> {
        // Umka crashes on a current folder that does not fit its path buffer, and
        // truncates longer module paths.
        let folder = std::env::current_dir()
            .map_err(|error| Error::refused(format!("there is no current folder: {error}")))?;
        let folder_len = folder.as_os_str().len();
        if folder_len >= MAX_PATH {
            return Err(Error::refused(
                "the path of the current folder is longer than Umka holds",
            ));
        }
        if !(MIN_STACK_SLOTS..=MAX_STACK_SLOTS).contains(&self.stack_size) {
            return Err(Error::refused(format!(
                "the stack size must be {MIN_STACK_SLOTS} to {MAX_STACK_SLOTS} slots"
            )));
        }
        let previous = WARNINGS.with_borrow_mut(core::mem::take);
        let result = self.build(file_name, source, folder_len);
        WARNINGS.with_borrow_mut(|warnings| *warnings = previous);
        result
    }

    fn build(self, file_name: &str, source: &str, folder_len: usize) -> Result<Interpreter> {
        let main_name = path_text("the main file", file_name, folder_len)?;
        let main_source = text("the source", source)?;
        let arguments = self
            .args
            .iter()
            .map(|arg| text("an argument", arg))
            .collect::<Result<Vec<_>>>()?;
        let mut argv: Vec<*mut c_char> = arguments
            .iter()
            .map(|arg| arg.as_ptr().cast_mut())
            .collect();
        argv.push(core::ptr::null_mut());
        let count =
            c_int::try_from(arguments.len()).map_err(|_| Error::refused("too many arguments"))?;
        let modules = self
            .modules
            .iter()
            .map(|(name, source)| {
                Ok((
                    name.as_str(),
                    path_text("a module", name, folder_len)?,
                    text("the source of a module", source)?,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        if let Some((name, _)) = self.hosts.iter().find(|(name, _)| !is_identifier(name)) {
            return Err(Error::refused(format!("`{name}` is not an Umka name")));
        }

        // SAFETY: allocation has no preconditions.
        let umka = NonNull::new(unsafe { ffi::rumka_alloc() })
            .ok_or_else(|| Error::refused("Umka could not allocate an interpreter"))?;
        // Frees the interpreter on every way out. What it points to is declared
        // before it, so that it is freed after it.
        let hook_entry;
        let hosts: Vec<Owned<HostEntry>> = self
            .hosts
            .into_iter()
            .map(|(name, function)| Owned::new(HostEntry::new(name, function)))
            .collect();
        hook_entry = self.hook.map(|hook| Owned::new(HookEntry::new(hook)));
        let handle = Handle(umka);
        let umka = handle.0.as_ptr();

        let mut paths = Paths::default();
        // SAFETY: the strings are NUL-terminated, `argv` holds `count` of them and
        // a null, and Umka copies what it keeps. The shim contains errors.
        let initialised = unsafe {
            ffi::rumka_init(
                umka,
                main_name.as_ptr(),
                main_source.as_ptr(),
                c_int::try_from(self.stack_size).map_err(|_| Error::refused("stack too large"))?,
                count,
                argv.as_mut_ptr(),
                self.file_system,
                self.native_modules,
                Some(warning),
            )
        };
        if !initialised {
            // SAFETY: the interpreter is allocated.
            return Err(unsafe { compile_error(umka, &paths) });
        }

        // SAFETY: the interpreter is initialised.
        paths.folder = unsafe { regularized(umka, c"x") }
            .and_then(|path| path.strip_suffix('x').map(str::to_owned))
            .unwrap_or_default();
        let names = std::iter::once((file_name, &main_name))
            .chain(modules.iter().map(|(name, path, _)| (*name, path)));
        for (given, path) in names {
            // SAFETY: as above.
            if let Some(full) = unsafe { regularized(umka, path) } {
                paths.names.push((full, given.to_owned()));
            }
        }

        if let Some(entry) = &hook_entry {
            // SAFETY: the entry lives as long as the interpreter.
            let set = unsafe { ffi::rumka_set_hook(umka, Some(hook), entry.as_ptr().cast()) };
            if !set {
                // SAFETY: as above.
                return Err(unsafe { compile_error(umka, &paths) });
            }
        }
        // SAFETY: initialised and not yet compiled; `hosts` stays where it is
        // for as long as the interpreter.
        unsafe {
            add_modules(umka, &modules, &paths)?;
            add_hosts(umka, &hosts, &paths)?;
        }
        // SAFETY: initialised and not yet compiled.
        if !unsafe { ffi::rumka_compile(umka) } {
            // SAFETY: as above.
            return Err(unsafe { compile_error(umka, &paths) });
        }

        let warnings = WARNINGS
            .with_borrow_mut(core::mem::take)
            .into_iter()
            .filter_map(|report| {
                Some(Warning {
                    location: report.location(&paths, true)?,
                    message: report.message,
                })
            })
            .collect();
        // SAFETY: the program is compiled, and `hosts` and `hook_entry` point to
        // nothing yet.
        let inner = unsafe { assemble(handle, hosts, hook_entry, paths, warnings) };
        inner.check_hosts()?;
        Ok(Interpreter { inner })
    }
}

/// The interpreter of a compiled program, told to its callbacks.
///
/// # Safety
///
/// The interpreter of `handle` is compiled.
unsafe fn assemble(
    handle: Handle,
    hosts: Vec<Owned<HostEntry>>,
    hook_entry: Option<Owned<HookEntry>>,
    paths: Paths,
    warnings: Vec<Warning>,
) -> Rc<Inner> {
    let umka = handle.0.as_ptr();
    let inner = Rc::new_cyclic(|this| Inner {
        umka: handle,
        hosts,
        hook: hook_entry,
        this: this.clone(),
        paths,
        warnings,
        // SAFETY: by the caller, the interpreter is compiled.
        compiler_pins: unsafe { host_refs(umka) },
        lock: Cell::new(0),
        failure: RefCell::new(None),
        cause: RefCell::new(None),
        interrupted: Cell::new(false),
        layouts: RefCell::new(HashMap::new()),
        pointers: RefCell::new(HashMap::new()),
    });
    // Nothing calls them before this: compiling runs no program code.
    for entry in &inner.hosts {
        entry.inner.set(Rc::as_ptr(&inner));
    }
    if let Some(entry) = &inner.hook {
        entry.inner.set(Rc::as_ptr(&inner));
    }
    inner
}

/// Adds the modules given as strings.
///
/// # Safety
///
/// `umka` is initialised and not yet compiled.
unsafe fn add_modules(
    umka: *mut ffi::Umka,
    modules: &[(&str, CString, CString)],
    paths: &Paths,
) -> Result<()> {
    for (name, path, source) in modules {
        // SAFETY: NUL-terminated strings, which Umka copies.
        match unsafe { ffi::rumka_add_module(umka, path.as_ptr(), source.as_ptr()) } {
            ffi::RUMKA_OK => {}
            // SAFETY: the interpreter is initialised.
            ffi::RUMKA_ERROR => return Err(unsafe { compile_error(umka, paths) }),
            _ => {
                return Err(Error::refused(format!(
                    "there is a module named {name} already"
                )));
            }
        }
    }
    Ok(())
}

/// Adds the host functions.
///
/// # Safety
///
/// `umka` is initialised and not yet compiled, and the entries stay at their
/// addresses for as long as it lives.
unsafe fn add_hosts(umka: *mut ffi::Umka, hosts: &[Owned<HostEntry>], paths: &Paths) -> Result<()> {
    for entry in hosts {
        let name = text("a name", &entry.name)?;
        // SAFETY: by the caller, the entry stays in place; the name is copied.
        let added = unsafe {
            let record = HostEntry::record(entry.as_ptr());
            ffi::rumka_add_host(umka, name.as_ptr(), record)
        };
        match added {
            ffi::RUMKA_OK => {}
            // SAFETY: the interpreter is initialised.
            ffi::RUMKA_ERROR => return Err(unsafe { compile_error(umka, paths) }),
            _ => {
                return Err(Error::refused(format!(
                    "there is a function named `{}` already",
                    entry.name
                )));
            }
        }
    }
    Ok(())
}

/// The number of heap values that are pinned.
///
/// # Safety
///
/// `umka` is an initialised interpreter.
unsafe fn host_refs(umka: *mut ffi::Umka) -> usize {
    // SAFETY: by the caller.
    usize::try_from(unsafe { ffi::rumka_host_refs(umka) }).unwrap_or(0)
}

/// The absolute path Umka makes of `path`.
///
/// # Safety
///
/// `umka` is an initialised interpreter.
unsafe fn regularized(umka: *mut ffi::Umka, path: &CStr) -> Option<String> {
    let mut buffer = [0 as c_char; ffi::RUMKA_NAME_SIZE as usize];
    // SAFETY: the buffer has the size the shim writes at most.
    if !unsafe { ffi::rumka_regularize(umka, path.as_ptr(), buffer.as_mut_ptr()) } {
        return None;
    }
    // SAFETY: the shim wrote a NUL-terminated string into the zeroed buffer.
    let full = unsafe { CStr::from_ptr(buffer.as_ptr()) };
    Some(full.to_string_lossy().into_owned())
}

/// A compiled program and its state.
///
/// An interpreter belongs to the thread that made it: it is neither `Send` nor
/// `Sync`. Several may live on one thread or on several threads at once.
///
/// A run that fails, or calls `exit()`, ends the interpreter: every later call
/// returns [`ErrorKind::Terminated`].
///
/// ```compile_fail
/// fn send<T: Send>() {}
/// send::<rumka::Interpreter>();
/// ```
///
/// ```compile_fail
/// fn sync<T: Sync>() {}
/// sync::<rumka::Interpreter>();
/// ```
pub struct Interpreter {
    inner: Rc<Inner>,
}

impl Interpreter {
    /// The settings of a new interpreter.
    pub fn builder() -> Builder {
        Builder::new()
    }

    /// Compiles `source` with the default settings.
    ///
    /// # Errors
    ///
    /// As [`Builder::compile`].
    pub fn new(file_name: &str, source: &str) -> Result<Self> {
        Builder::new().compile(file_name, source)
    }

    /// Runs `main`. A program without one does nothing.
    ///
    /// # Errors
    ///
    /// When the program fails or calls `exit()`, and when the interpreter has
    /// terminated.
    ///
    /// # Panics
    ///
    /// Passes on the panic of a host function that the program called.
    pub fn run(&self) -> Result<()> {
        self.inner.run()
    }

    /// A top-level function of the main file.
    ///
    /// # Errors
    ///
    /// When there is no such function.
    pub fn function(&self, name: &str) -> Result<Function> {
        self.inner.find(None, name)
    }

    /// A top-level function of an imported module, given by its path relative to
    /// the current folder.
    ///
    /// # Errors
    ///
    /// When there is no such function.
    pub fn function_in(&self, module: &str, name: &str) -> Result<Function> {
        self.inner.find(Some(module), name)
    }

    /// Calls a top-level function of the main file.
    ///
    /// # Errors
    ///
    /// As [`function`](Self::function) and [`Function::call`].
    ///
    /// # Panics
    ///
    /// Passes on the panic of a host function that the program called.
    pub fn call<R: FromUmka>(&self, name: &str, args: impl IntoArgs) -> Result<R> {
        self.function(name)?.call(args)
    }

    /// The warnings of the compiler.
    #[must_use]
    pub fn warnings(&self) -> &[Warning] {
        &self.inner.warnings
    }

    /// Whether an error or `exit()` has ended the interpreter.
    #[must_use]
    pub fn is_terminated(&self) -> bool {
        !self.inner.alive()
    }

    /// The bytes the interpreter's heap holds.
    #[must_use]
    pub fn memory_usage(&self) -> usize {
        self.inner.memory_usage()
    }

    /// How many values of the interpreter's heap the host is keeping alive, one
    /// for each [`Function`] that holds captured values.
    #[must_use]
    pub fn pinned_values(&self) -> usize {
        // SAFETY: the interpreter is alive.
        let pins = unsafe { host_refs(self.inner.umka()) };
        pins.saturating_sub(self.inner.compiler_pins)
    }
}

impl fmt::Debug for Interpreter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Interpreter")
            .field("terminated", &self.is_terminated())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_shown_as_they_were_given() {
        let paths = Paths {
            folder: "/work/".into(),
            names: vec![("/work/a.um".into(), "./a.um".into())],
        };
        assert_eq!(paths.show("/work/a.um"), "./a.um");
        assert_eq!(paths.show("/work/lib/std.um"), "lib/std.um");
        assert_eq!(paths.show("/work/"), "/work/");
        assert_eq!(paths.show("/other/b.um"), "/other/b.um");
        assert_eq!(Paths::default().show("/work/a.um"), "/work/a.um");
    }

    #[test]
    fn names_of_functions_are_identifiers() {
        assert!(is_identifier("_a1"));
        assert!(!is_identifier(""));
        assert!(!is_identifier("1a"));
        assert!(!is_identifier("a-b"));
        assert!(!is_identifier("a::b"));
        assert!(!is_identifier(&"a".repeat(256)));
    }

    #[test]
    fn a_path_must_fit_with_the_folder() {
        assert!(path_text("x", "a.um", 100).is_ok());
        assert!(path_text("x", "", 1).is_err());
        assert!(path_text("x", "a.um", 250).is_err());
        assert!(path_text("x", "/a.um", 250).is_ok());
        assert!(path_text("x", "a\0.um", 1).is_err());
    }
}
