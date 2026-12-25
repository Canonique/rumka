// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! What Umka calls back into: host functions and hooks.

use core::cell::{Cell, OnceCell};
use core::ffi::{CStr, c_char, c_int, c_void};
use core::ops::ControlFlow;

use rumka_sys as ffi;

use crate::convert::{FromUmka, IntoArgs, ToUmka};
use crate::error::{Error, ErrorKind, Frame, Location, Result, counted};
use crate::function::Function;
use crate::host::capture;
use crate::interp::Inner;
use crate::slot::{self, SLOT};
use crate::types::{Kind, TypeRef};
use crate::value::{Budget, ValueMut, ValueRef};

type Check = fn(&[TypeRef<'_>], TypeRef<'_>) -> Result<(), String>;
type Invoke = Box<dyn Fn(&Call<'_>) -> Result<()>>;

/// A Rust function or closure, ready to be given to a program. Made by
/// [`IntoHostFunction`] and [`IntoContextFunction`].
pub struct HostFunction {
    check: Check,
    invoke: Invoke,
}

/// A closure that a program can call: `Fn(A, B, ...) -> R` with up to twelve
/// parameters of [`FromUmka`] types and a result of a [`HostReturn`] type.
///
/// It is `Fn`, not `FnMut`: a program may call it again while it is running, so
/// keep mutable state in a `Cell` or a `RefCell`.
pub trait IntoHostFunction<Args> {
    /// Erases the types.
    fn into_host_function(self) -> HostFunction;
}

/// Like [`IntoHostFunction`], for a closure whose first parameter is the
/// [`Context`] of the call.
pub trait IntoContextFunction<Args> {
    /// Erases the types.
    fn into_host_function(self) -> HostFunction;
}

/// What a host function returns: a [`ToUmka`] value, or a `Result` of one whose
/// error stops the program.
pub trait HostReturn {
    /// Whether it can be written as the result type `ty`.
    fn accepts(ty: TypeRef<'_>) -> bool;

    /// Writes the result.
    ///
    /// # Errors
    ///
    /// The error of an `Err`, or that the value does not fit.
    fn write(self, target: &mut ValueMut<'_>) -> Result<()>;
}

impl<T: ToUmka> HostReturn for T {
    fn accepts(ty: TypeRef<'_>) -> bool {
        <T as ToUmka>::accepts(ty)
    }

    fn write(self, target: &mut ValueMut<'_>) -> Result<()> {
        self.to_umka(target)
    }
}

impl<T: ToUmka, E> HostReturn for Result<T, E>
where
    E: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    fn accepts(ty: TypeRef<'_>) -> bool {
        <T as ToUmka>::accepts(ty)
    }

    fn write(self, target: &mut ValueMut<'_>) -> Result<()> {
        self.map_err(Error::host)?.to_umka(target)
    }
}

type Accepts = (fn(TypeRef<'_>) -> bool, fn() -> &'static str);

fn check_types(
    params: &[TypeRef<'_>],
    result: TypeRef<'_>,
    accepts: &[Accepts],
    returns: Accepts,
) -> Result<(), String> {
    if params.len() != accepts.len() {
        return Err(format!(
            "it has {}, the host function takes {}",
            counted(params.len(), "parameter"),
            accepts.len()
        ));
    }
    for (index, (param, (accepts, name))) in params.iter().zip(accepts).enumerate() {
        if !accepts(*param) {
            return Err(format!(
                "parameter {} is {param}, which {} cannot be read from",
                index + 1,
                name()
            ));
        }
    }
    let (accepts, name) = returns;
    if !accepts(result) {
        return Err(format!(
            "the result is {result}, which {} cannot be written as",
            name()
        ));
    }
    Ok(())
}

macro_rules! host_functions {
    ($($arg:ident $index:tt),*) => {
        impl<Func, R, $($arg),*> IntoHostFunction<($($arg,)*)> for Func
        where
            Func: Fn($($arg),*) -> R + 'static,
            R: HostReturn + 'static,
            $($arg: FromUmka + 'static),*
        {
            fn into_host_function(self) -> HostFunction {
                HostFunction {
                    check: |params, result| {
                        check_types(
                            params,
                            result,
                            &[$((
                                <$arg as FromUmka>::accepts as fn(TypeRef<'_>) -> bool,
                                core::any::type_name::<$arg> as fn() -> &'static str,
                            )),*],
                            (R::accepts, core::any::type_name::<R>),
                        )
                    },
                    #[allow(non_snake_case, unused_variables)]
                    invoke: Box::new(move |call| {
                        $(let $arg = call.arg::<$arg>($index)?;)*
                        call.finish(self($($arg),*))
                    }),
                }
            }
        }

        impl<Func, R, $($arg),*> IntoContextFunction<($($arg,)*)> for Func
        where
            Func: Fn(&Context<'_>, $($arg),*) -> R + 'static,
            R: HostReturn + 'static,
            $($arg: FromUmka + 'static),*
        {
            fn into_host_function(self) -> HostFunction {
                HostFunction {
                    check: |params, result| {
                        check_types(
                            params,
                            result,
                            &[$((
                                <$arg as FromUmka>::accepts as fn(TypeRef<'_>) -> bool,
                                core::any::type_name::<$arg> as fn() -> &'static str,
                            )),*],
                            (R::accepts, core::any::type_name::<R>),
                        )
                    },
                    #[allow(non_snake_case)]
                    invoke: Box::new(move |call| {
                        $(let $arg = call.arg::<$arg>($index)?;)*
                        call.finish(self(&call.context(), $($arg),*))
                    }),
                }
            }
        }
    };
}

host_functions!();
host_functions!(A 0);
host_functions!(A 0, B 1);
host_functions!(A 0, B 1, C 2);
host_functions!(A 0, B 1, C 2, D 3);
host_functions!(A 0, B 1, C 2, D 3, E 4);
host_functions!(A 0, B 1, C 2, D 3, E 4, F 5);
host_functions!(A 0, B 1, C 2, D 3, E 4, F 5, G 6);
host_functions!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7);
host_functions!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8);
host_functions!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9);
host_functions!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10);
host_functions!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11);

/// One call of a host function that a program makes.
struct Call<'a> {
    name: &'a str,
    inner: &'a Inner,
    params: *mut ffi::UmkaStackSlot,
    types: &'a [*const ffi::UmkaType],
    result_type: TypeRef<'a>,
    result: *mut u8,
}

impl<'a> Call<'a> {
    fn context(&self) -> Context<'a> {
        Context { inner: self.inner }
    }

    fn arg<T: FromUmka>(&self, index: usize) -> Result<T> {
        let _converting = self.inner.converting();
        let budget = Budget::new();
        let ty = self.types.get(index).copied();
        // SAFETY: the types are those of the prototype of this interpreter.
        let ty = ty.and_then(|ty| unsafe { TypeRef::new(ty, self.inner) });
        let at = i32::try_from(index)
            .ok()
            // SAFETY: `params` is the frame Umka passed to the host function.
            .map(|index| unsafe { ffi::umkaGetParam(self.params, index) });
        let (Some(ty), Some(at)) = (ty, at.filter(|at| !at.is_null())) else {
            return Err(Error::conversion("there is no such parameter"));
        };
        // SAFETY: the parameter is a value of its declared type, and no Umka
        // code runs while the lock is held.
        let value = unsafe { ValueRef::new(ty, at.cast::<u8>(), &budget) };
        value.get().map_err(|error| {
            Error::conversion(format!(
                "argument {} of {}: {}",
                index + 1,
                self.name,
                error.message()
            ))
        })
    }

    /// Says which function a value that does not fit came from; an error of the
    /// host function itself passes as it is.
    fn result_of(&self, error: Error) -> Error {
        if error.kind() == ErrorKind::Conversion {
            Error::conversion(format!("result of {}: {}", self.name, error.message()))
        } else {
            error
        }
    }

    fn finish<R: HostReturn>(&self, value: R) -> Result<()> {
        let _converting = self.inner.converting();
        let budget = Budget::new();
        let ty = self.result_type;
        if ty.is_structured() {
            // The storage is the caller's and holds anything: clear it, so that
            // whatever the value does not write is not taken for a pointer.
            // SAFETY: for a structured type `result` is storage of its size.
            unsafe { self.result.write_bytes(0, ty.size()) };
            // SAFETY: zeroed storage of this type, which the caller's frame
            // keeps reachable.
            let mut target = unsafe { ValueMut::new(ty, self.result, &budget) };
            return value
                .write(&mut target)
                .map_err(|error| self.result_of(error));
        }
        let mut memory = [0_u64; 1];
        // SAFETY: a zeroed slot holds any scalar, and it is copied to the result
        // before any Umka code runs.
        let mut target = unsafe { ValueMut::new(ty, memory.as_mut_ptr().cast(), &budget) };
        value
            .write(&mut target)
            .map_err(|error| self.result_of(error))?;
        if let Some(scalar) = ty.scalar() {
            // SAFETY: `memory` and the result slot are one slot each.
            unsafe { slot::widen(memory.as_ptr().cast(), scalar, self.result) };
        }
        Ok(())
    }
}

const _: () = assert!(size_of::<ffi::UmkaStackSlot>() == SLOT);

/// What C keeps for one host function.
pub(crate) struct HostEntry {
    pub(crate) name: String,
    raw: Cell<ffi::RumkaHost>,
    pub(crate) inner: Cell<*const Inner>,
    /// The parameter types of the prototype the program declared.
    pub(crate) types: OnceCell<Vec<*const ffi::UmkaType>>,
    function: HostFunction,
}

impl HostEntry {
    pub(crate) fn new(name: String, function: HostFunction) -> Self {
        HostEntry {
            name,
            raw: Cell::new(ffi::RumkaHost {
                invoke: None,
                data: core::ptr::null_mut(),
            }),
            inner: Cell::new(core::ptr::null()),
            types: OnceCell::new(),
            function,
        }
    }

    /// The record to register, which points back to the entry.
    ///
    /// # Safety
    ///
    /// `entry` stays where it is while C holds the record.
    pub(crate) unsafe fn record(entry: *mut HostEntry) -> *mut ffi::RumkaHost {
        // SAFETY: the caller passes a live entry.
        let raw = unsafe { &(*entry).raw };
        raw.set(ffi::RumkaHost {
            invoke: Some(invoke),
            data: entry.cast(),
        });
        raw.as_ptr()
    }

    pub(crate) fn check(&self, params: &[TypeRef<'_>], result: TypeRef<'_>) -> Result<(), String> {
        (self.function.check)(params, result)
    }
}

/// The function Umka's external functions end up in.
unsafe extern "C" fn invoke(
    data: *mut c_void,
    _umka: *mut ffi::Umka,
    params: *mut ffi::UmkaStackSlot,
    result_type: *const ffi::UmkaType,
    result: *mut c_void,
) -> c_int {
    // SAFETY: `data` is the entry given to `HostEntry::record`, which lives as
    // long as the interpreter that is calling.
    let entry = unsafe { &*data.cast::<HostEntry>() };
    // SAFETY: the pointer is null or the interpreter's state, which whoever is
    // running the program keeps alive.
    let Some(inner) = (unsafe { entry.inner.get().as_ref() }) else {
        return 1;
    };
    let outcome = capture(|| {
        // SAFETY: the type of the result, of this interpreter.
        let result_type = unsafe { TypeRef::new(result_type, inner) };
        let (Some(result_type), Some(types)) = (result_type, entry.types.get()) else {
            return Err(Error::conversion("the host function has no prototype"));
        };
        let call = Call {
            name: &entry.name,
            inner,
            params,
            types,
            result_type,
            result: result.cast(),
        };
        (entry.function.invoke)(&call).map_err(|error| {
            let stack = behind_prototype(inner.stack());
            let location = stack.first().map(Frame::location);
            error.with_location(location, stack)
        })
    });
    match outcome {
        Ok(()) => 0,
        Err(failure) => {
            inner.record(failure);
            1
        }
    }
}

/// The innermost frame of a host call is the prototype itself; the call that
/// matters is the one behind it.
fn behind_prototype(mut stack: Vec<Frame>) -> Vec<Frame> {
    if stack.len() > 1 {
        stack.remove(0);
    }
    stack
}

impl Frame {
    pub(crate) fn location(&self) -> Location {
        Location {
            file: self.file.clone(),
            line: self.line,
            column: None,
            function: Some(self.function.clone()),
        }
    }
}

/// The view a host function has of the interpreter that called it.
///
/// It cannot be kept beyond the call:
///
/// ```compile_fail
/// use std::cell::RefCell;
/// use rumka::{Context, Interpreter};
///
/// let kept: RefCell<Vec<&Context<'static>>> = RefCell::new(Vec::new());
/// Interpreter::builder().register_with_context("f", move |cx: &Context<'_>| {
///     kept.borrow_mut().push(cx);
/// });
/// ```
pub struct Context<'a> {
    inner: &'a Inner,
}

impl Context<'_> {
    /// A top-level function of the main file.
    ///
    /// # Errors
    ///
    /// When there is no such function.
    pub fn function(&self, name: &str) -> Result<Function> {
        self.inner.find(None, name)
    }

    /// A top-level function of an imported module.
    ///
    /// # Errors
    ///
    /// When there is no such function.
    pub fn function_in(&self, module: &str, name: &str) -> Result<Function> {
        self.inner.find(Some(module), name)
    }

    /// Calls a top-level function of the main file, as
    /// [`Interpreter::call`](crate::Interpreter::call) does.
    ///
    /// # Errors
    ///
    /// As [`Function::call`]. An error of the program ends the whole run: return
    /// it from the host function.
    ///
    /// # Panics
    ///
    /// Passes on the panic of a host function that the program called.
    pub fn call<R: FromUmka>(&self, name: &str, args: impl IntoArgs) -> Result<R> {
        self.function(name)?.call(args)
    }

    /// The calls that led to this host function, the line that called it first.
    #[must_use]
    pub fn call_stack(&self) -> Vec<Frame> {
        behind_prototype(self.inner.stack())
    }

    /// The line of the program that called this host function.
    #[must_use]
    pub fn location(&self) -> Option<Location> {
        self.call_stack().first().map(Frame::location)
    }

    /// The bytes the interpreter's heap holds.
    #[must_use]
    pub fn memory_usage(&self) -> usize {
        self.inner.memory_usage()
    }
}

/// What a hook is told about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HookEvent {
    /// A function was entered.
    Call,
    /// A function is about to return.
    Return,
    /// Control passed to another fiber.
    Resume,
}

/// Where a hook was called from.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct HookInfo<'a> {
    /// What happened.
    pub event: HookEvent,
    /// The file of the function.
    pub file: &'a str,
    /// The function.
    pub function: &'a str,
    /// The number of the fiber; 0 is the main one.
    pub fiber: i32,
}

pub(crate) type Hook = Box<dyn Fn(&HookInfo<'_>) -> ControlFlow<()>>;

/// What C keeps for the hook.
pub(crate) struct HookEntry {
    pub(crate) inner: Cell<*const Inner>,
    hook: Hook,
}

impl HookEntry {
    pub(crate) fn new(hook: Hook) -> Self {
        HookEntry {
            inner: Cell::new(core::ptr::null()),
            hook,
        }
    }
}

/// The hook given to the shim. A non-zero result stops the program.
pub(crate) unsafe extern "C" fn hook(
    data: *mut c_void,
    event: c_int,
    file: *const c_char,
    function: *const c_char,
    fiber: c_int,
) -> c_int {
    // SAFETY: `data` is the entry registered, alive as long as the interpreter.
    let entry = unsafe { &*data.cast::<HookEntry>() };
    // SAFETY: as in `invoke`.
    let Some(inner) = (unsafe { entry.inner.get().as_ref() }) else {
        return 0;
    };
    let outcome = capture(|| {
        let _converting = inner.converting();
        let event = match u32::try_from(event) {
            Ok(0) => HookEvent::Call,
            Ok(1) => HookEvent::Return,
            _ => HookEvent::Resume,
        };
        let text = |text: *const c_char| {
            if text.is_null() {
                return "";
            }
            // SAFETY: a non-null name from Umka is a NUL-terminated string of
            // the compiled program.
            unsafe { CStr::from_ptr(text) }.to_str().unwrap_or("?")
        };
        let info = HookInfo {
            event,
            file: inner.paths.show(text(file)),
            function: text(function),
            fiber,
        };
        Ok((entry.hook)(&info))
    });
    match outcome {
        Ok(ControlFlow::Continue(())) => 0,
        Ok(ControlFlow::Break(())) => {
            inner.interrupt();
            1
        }
        Err(failure) => {
            inner.record(failure);
            1
        }
    }
}

impl TypeRef<'_> {
    /// Whether Umka passes a result of this type in storage of the caller.
    pub(crate) fn is_structured(self) -> bool {
        matches!(
            self.kind(),
            Kind::Array
                | Kind::DynArray
                | Kind::Map
                | Kind::Struct
                | Kind::Interface
                | Kind::Closure
        )
    }
}
