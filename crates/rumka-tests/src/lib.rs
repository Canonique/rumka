// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! What the tests of rumka share.

use std::fmt::Write;

use rumka::{Error, Interpreter, Result};

/// An error with everything a host can ask of it, for snapshots.
#[must_use]
pub fn report(error: &Error) -> String {
    let mut text = format!("{:?}\n{error}\n", error.kind());
    if let Some(location) = error.location() {
        writeln!(text, "function: {:?}", location.function).unwrap();
        writeln!(text, "line {} column {:?}", location.line, location.column).unwrap();
    }
    if let Some(code) = error.exit_code() {
        writeln!(text, "exit code {code}").unwrap();
    }
    for frame in error.call_stack() {
        writeln!(text, "  {frame}").unwrap();
    }
    text
}

/// Compiles a program without any settings and runs `main`.
///
/// # Errors
///
/// Whatever compiling or running reports.
pub fn run(source: &str) -> Result<Interpreter> {
    let interpreter = Interpreter::new("main.um", source)?;
    interpreter.run()?;
    Ok(interpreter)
}
