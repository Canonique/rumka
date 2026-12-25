// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! rUmka: [Umka](https://github.com/vtereshkov/umka-lang), the embeddable,
//! statically typed scripting language, for Rust.
//!
//! The `r` is Rust, before Umka. This is not a project of Umka's author.
//!
//! An [`Interpreter`] holds one compiled program. The host gives it Rust
//! functions and modules through a [`Builder`], runs it, and calls its
//! functions with Rust values.
//!
//! ```
//! use rumka::{Function, Interpreter};
//!
//! let interpreter = Interpreter::builder()
//!     .register("apply", |f: Function, x: i64| f.call::<i64>((x,)))
//!     .compile(
//!         "main.um",
//!         r#"
//!         fn apply(f: fn (x: int): int, x: int): int
//!
//!         fn scaled*(x: int): int {
//!             factor := 3
//!             return apply(fn (x: int): int |factor| { return factor * x }, x)
//!         }
//!         "#,
//!     )?;
//! assert_eq!(interpreter.call::<i64>("scaled", (14,))?, 42);
//! # Ok::<(), rumka::Error>(())
//! ```
//!
//! # Types
//!
//! A value crosses only between types that fit, checked against the types of the
//! compiled program; see [`FromUmka`] and [`ToUmka`]. Numbers are range checked
//! and never reinterpreted.
//!
//! # Errors, `exit` and panics
//!
//! An [`Error`] carries the file, line and function, and the column for compile
//! errors. A runtime error or `exit()` ends the interpreter, as it does in Umka.
//! A panic of a host function never crosses C: Umka stops, and the panic goes on
//! in the host.
//!
//! # Untrusted programs
//!
//! rUmka is **not a sandbox**, and nothing here shows Umka to be one. Treat a
//! program as code of the host: run only programs you trust, or run the
//! interpreter in a process of its own under the restrictions of the operating
//! system. What is known about Umka 2.0:
//!
//! - Its compiler has a fixed stack that a `switch` with 128 case values or 128
//!   nested conditions overflows. `rumka-sys` adds the missing check, so such a
//!   program has a compile error. Any other index past a fixed array **aborts the
//!   process** when built with GCC or Clang; MSVC has no such check.
//! - A `str` has a 32-bit length. From reading the code, `+=` past 2 GiB writes
//!   out of bounds.
//! - A program takes as much memory and time as it likes; see
//!   [`Builder::hook`] for what can be interrupted.
//!
//! [`Builder::file_system`], off by default, keeps a program that means no harm
//! from files, commands and the environment. Even with it off a program reads and
//! writes the standard streams.

#![deny(unsafe_op_in_unsafe_fn, missing_docs)]

/// The examples of the README run as tests.
#[cfg(doctest)]
#[doc = include_str!("../../../README.md")]
struct Readme;

mod callback;
mod convert;
mod error;
mod frame;
mod function;
mod host;
mod interp;
mod slot;
mod types;
mod value;

pub use callback::{
    Context, HookEvent, HookInfo, HostFunction, HostReturn, IntoContextFunction, IntoHostFunction,
};
pub use convert::{Char, FromUmka, IntoArgs, ToUmka};
pub use error::{Error, ErrorKind, Frame, Location, Result, Warning};
pub use function::Function;
pub use interp::{Builder, Interpreter};
pub use types::{Field, Kind, TypeRef};
pub use value::{Value, ValueMut, ValueRef};
