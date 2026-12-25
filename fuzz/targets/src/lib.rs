// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! What each fuzz target does with its bytes. A panic, an abort or a report of
//! a sanitizer is a finding.
//!
//! No target gives a program the file system or native modules. `compile`
//! compiles fuzzed text and never runs it; `values` runs only the fixed
//! program below, none of whose loops depend on the input.

mod compile;
mod values;

pub use compile::compile;
pub use values::values;
