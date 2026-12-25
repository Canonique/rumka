// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! What must not compile: an interpreter or a value on another thread or past its
//! life, and types that cannot cross.
//!
//! The messages are those of one compiler, so CI runs this test with that one:
//! see `CONTRIBUTING.md`.

#[test]
#[ignore = "its messages are those of one compiler; CI runs it with that one"]
fn what_does_not_compile() {
    trybuild::TestCases::new().compile_fail("tests/ui/*.rs");
}
