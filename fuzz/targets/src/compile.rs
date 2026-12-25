// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! Compiling untrusted text.

use rumka::{Function, Interpreter, Value};

/// Longer inputs are cut: Umka's compiler is slow on some.
const LIMIT: usize = 1 << 14;

const MODULE: &str = "type T* = struct { a: int; b: []str }\n\
                      const c* = 3\n\
                      fn f*(x: T): (int, str) { return x.a, \"\" }";

/// Compiles the text as a main file that has a module and host functions of
/// several shapes to import and declare. Nothing of it runs.
pub fn compile(data: &[u8]) {
    let data = &data[..data.len().min(LIMIT)];
    let source = String::from_utf8_lossy(data).replace('\0', " ");
    let result = Interpreter::builder()
        .stack_size(1 << 12)
        .module("m.um", MODULE)
        .register("h0", || ())
        .register("h1", |_: i64, _: String| 0.5_f64)
        .register("h2", |v: Vec<Value>| v)
        .register("h3", |v: Value| v)
        .register("h4", |_: Function, v: Option<i64>| (v.unwrap_or(0), true))
        .compile("main.um", &source);
    match result {
        Ok(interpreter) => {
            for warning in interpreter.warnings() {
                let _ = warning.to_string();
            }
            if let Ok(main) = interpreter.function("main") {
                let _ = main.signature();
            }
        }
        Err(error) => {
            let _ = error.to_string();
        }
    }
}
