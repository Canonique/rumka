// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! Handles to functions of a program.

use core::ffi::c_void;
use core::fmt;
use std::rc::{Rc, Weak};

use rumka_sys as ffi;

use crate::convert::{FromUmka, IntoArgs};
use crate::error::{Error, ErrorKind, Result};
use crate::interp::Inner;
use crate::types::TypeRef;

/// A function of a program: a top-level one looked up by name, or a function
/// value the program handed over, closures and bound methods included.
///
/// It may outlive the [`Interpreter`](crate::Interpreter); calling it then is an
/// error. While it lives, what a closure captured is kept alive in the
/// interpreter.
pub struct Function {
    inner: Weak<Inner>,
    // The closure as Umka holds it: the entry point and the captured values.
    pub(crate) entry: i64,
    pub(crate) upvalue: *mut c_void,
    pub(crate) upvalue_type: *const ffi::UmkaType,
    // The function type, part of the compiled program.
    pub(crate) ty: *const ffi::UmkaType,
    name: Option<Rc<str>>,
}

impl Function {
    /// # Safety
    ///
    /// The closure parts are those of a live function value of type `ty` in the
    /// interpreter of `ty`.
    pub(crate) unsafe fn new(
        ty: TypeRef<'_>,
        entry: i64,
        upvalue: *mut c_void,
        upvalue_type: *const ffi::UmkaType,
        name: Option<Rc<str>>,
    ) -> Self {
        let function = Function {
            inner: ty.inner.weak(),
            entry,
            upvalue,
            upvalue_type,
            ty: ty.raw(),
            name,
        };
        function.pin(ty.inner);
        function
    }

    /// Keeps the captured values alive until the drop of this handle.
    fn pin(&self, inner: &Inner) {
        if !self.upvalue.is_null() {
            // SAFETY: the pointer is a value of this interpreter; the shim
            // contains Umka errors. A failure terminates the interpreter, after
            // which nothing is collected.
            unsafe { ffi::rumka_inc_ref(inner.umka(), self.upvalue) };
        }
    }

    /// Writes the closure to `at`, which holds a closure of type `wanted`.
    ///
    /// # Safety
    ///
    /// `at` is valid for writes of a closure in the interpreter of `wanted`.
    pub(crate) unsafe fn store(&self, wanted: TypeRef<'_>, at: *mut u8) -> Result<()> {
        if !core::ptr::eq(self.inner.as_ptr(), wanted.inner) {
            return Err(Error::conversion(
                "a function cannot move to another interpreter",
            ));
        }
        // SAFETY: the type is one of the interpreter just checked.
        let ty = unsafe { TypeRef::new(self.ty, wanted.inner) };
        match ty {
            Some(ty) if ty.equivalent(wanted) => {}
            Some(ty) => {
                return Err(Error::conversion(format!(
                    "a function of type {ty} cannot be used as {wanted}"
                )));
            }
            None => return Err(Error::conversion("the function has no type")),
        }
        // SAFETY: `at` holds a closure and the parts are of an equivalent type.
        unsafe { ffi::rumka_closure_set(at.cast(), self.entry, self.upvalue, self.upvalue_type) };
        Ok(())
    }

    /// Calls the function and reads its result as `R`.
    ///
    /// The number and the types of the arguments and `R` are checked against the
    /// function's type before anything runs.
    ///
    /// # Errors
    ///
    /// When an argument or the result does not fit, when the program fails or
    /// calls `exit()`, and when the interpreter is gone or has terminated.
    ///
    /// # Panics
    ///
    /// Passes on the panic of a host function that the program called.
    // By value, as a tuple of arguments reads best.
    #[allow(clippy::needless_pass_by_value)]
    pub fn call<R: FromUmka>(&self, args: impl IntoArgs) -> Result<R> {
        // Held for the whole call, so that dropping the interpreter from a host
        // function frees nothing before the call has returned.
        let inner = self
            .inner
            .upgrade()
            .ok_or_else(|| Error::new(ErrorKind::Terminated, "the interpreter has been dropped"))?;
        inner.call(self, &args)
    }

    /// The name, for a function looked up by name.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// The type, such as `fn (x: int): str`. `None` once the interpreter is
    /// dropped.
    #[must_use]
    pub fn signature(&self) -> Option<String> {
        let inner = self.inner.upgrade()?;
        // SAFETY: the type belongs to this interpreter, which is alive.
        unsafe { TypeRef::new(self.ty, &inner) }.map(TypeRef::name)
    }
}

impl Clone for Function {
    fn clone(&self) -> Self {
        let function = Function {
            inner: self.inner.clone(),
            entry: self.entry,
            upvalue: self.upvalue,
            upvalue_type: self.upvalue_type,
            ty: self.ty,
            name: self.name.clone(),
        };
        if let Some(inner) = self.inner.upgrade() {
            function.pin(&inner);
        }
        function
    }
}

impl Drop for Function {
    fn drop(&mut self) {
        if self.upvalue.is_null() {
            return;
        }
        // Gone with the interpreter otherwise.
        if let Some(inner) = self.inner.upgrade() {
            // SAFETY: the pointer was pinned when this handle was made.
            unsafe { ffi::rumka_dec_ref(inner.umka(), self.upvalue) };
        }
    }
}

/// Two handles are equal when they are the same closure of the same interpreter.
impl PartialEq for Function {
    fn eq(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.inner, &other.inner)
            && self.entry == other.entry
            && self.upvalue == other.upvalue
    }
}

impl fmt::Debug for Function {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Function")
            .field("name", &self.name())
            .field("signature", &self.signature())
            .finish_non_exhaustive()
    }
}
