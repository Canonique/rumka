// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

fn main() {
    let interpreter = rumka::Interpreter::new("main.um", "fn f*(x: int): int { return x }").unwrap();
    let _ = interpreter.call::<std::path::PathBuf>("f", (1,));
    let _ = interpreter.call::<i64>("f", (std::time::Duration::ZERO,));
    // A tuple of arguments, not a single value.
    let _ = interpreter.call::<i64>("f", 1);
}
