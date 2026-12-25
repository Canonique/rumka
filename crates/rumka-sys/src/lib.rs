// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-2-Clause

//! Raw bindings to [Umka](https://github.com/vtereshkov/umka-lang) 2.0, built
//! from the sources this crate carries.
//!
//! The `umka*` items are Umka's embedding API, `umka_api.h`. The `rumka*` items
//! are a small C shim of this project, `shim/rumka_shim.h`, which the safe crate
//! [`rumka`](https://github.com/Canonique/rumka) is built on.
//!
//! Nothing here is safe to use without reading Umka's sources: an error inside
//! Umka leaves a call with `longjmp()`, and `umkaRun` or `umkaCall` after an
//! error jumps into a frame that has returned. Use `rumka` unless you need the
//! C API itself.

#![no_std]

mod bindings;

pub use bindings::*;

// The shim asserts the same on the C side.
const _: () = assert!(core::mem::size_of::<UmkaStackSlot>() == 8);
