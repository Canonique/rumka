// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! Keeping what C holds pointers to, and keeping Rust panics out of C. Nothing
//! here calls into C, so miri checks it.

use core::ptr::NonNull;
use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::error::{Error, Result};

/// A heap value whose address is given to C. Unlike a `Box`, moving this handle
/// does not invalidate pointers to the value.
pub(crate) struct Owned<T>(NonNull<T>);

impl<T> Owned<T> {
    pub(crate) fn new(value: T) -> Self {
        Owned(NonNull::from(Box::leak(Box::new(value))))
    }

    /// The address to hand out. It stays valid until this handle is dropped.
    pub(crate) fn as_ptr(&self) -> *mut T {
        self.0.as_ptr()
    }
}

impl<T> core::ops::Deref for Owned<T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: the value lives until the drop of this handle, and only shared
        // references to it are ever made.
        unsafe { self.0.as_ref() }
    }
}

impl<T> Drop for Owned<T> {
    fn drop(&mut self) {
        // SAFETY: the pointer came from a leaked box and is freed only here.
        drop(unsafe { Box::from_raw(self.0.as_ptr()) });
    }
}

/// What a callback left for the call that is running it to report.
pub(crate) enum Failure {
    Error(Error),
    Panic(Box<dyn Any + Send>),
}

/// Runs a callback that C called, so that nothing unwinds into C.
pub(crate) fn capture<T>(callback: impl FnOnce() -> Result<T>) -> Result<T, Failure> {
    // Unwind safety: a panic terminates the interpreter and is resumed in the
    // host once C has returned.
    match catch_unwind(AssertUnwindSafe(callback)) {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(Failure::Error(error)),
        Err(payload) => Err(Failure::Panic(payload)),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;
    use crate::error::ErrorKind;

    struct Entry {
        calls: Cell<u32>,
        closure: Box<dyn Fn() -> u32>,
    }

    /// The shape of a trampoline: a pointer as C keeps it, and nothing else.
    unsafe fn call(data: *mut core::ffi::c_void) -> u32 {
        // SAFETY: the test passes the address of a live `Entry`.
        let entry = unsafe { &*data.cast::<Entry>() };
        entry.calls.set(entry.calls.get() + 1);
        (entry.closure)()
    }

    struct Count(Rc<Cell<u32>>);

    impl Drop for Count {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    #[test]
    fn a_pointer_stays_valid_while_the_handle_moves() {
        let drops = Rc::new(Cell::new(0));
        let count = Count(Rc::clone(&drops));
        let entry = Owned::new(Entry {
            calls: Cell::new(0),
            closure: Box::new(move || {
                let _keep = &count;
                5
            }),
        });
        let data = entry.as_ptr().cast();
        let mut moved = Vec::new();
        moved.push(entry);
        moved.reserve(100);

        // SAFETY: the handle in `moved` keeps the entry alive.
        unsafe {
            assert_eq!(call(data), 5);
            assert_eq!(call(data), 5);
        }
        assert_eq!(moved[0].calls.get(), 2);
        assert_eq!(drops.get(), 0);
        drop(moved);
        assert_eq!(drops.get(), 1);
    }

    #[test]
    fn a_result_an_error_and_a_panic_are_told_apart() {
        assert!(matches!(capture(|| Ok(1)), Ok(1)));
        let error = capture::<()>(|| Err(Error::new(ErrorKind::Host, "no")));
        assert!(matches!(error, Err(Failure::Error(e)) if e.message() == "no"));
        let panic = capture::<()>(|| std::panic::panic_any(42_u8));
        assert!(matches!(panic, Err(Failure::Panic(p)) if p.downcast_ref() == Some(&42_u8)));
    }
}
