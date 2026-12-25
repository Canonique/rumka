// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

fn main() {
    let interpreter = rumka::Interpreter::new("main.um", "fn main() {}").unwrap();
    let function = interpreter.function("main").unwrap();
    std::thread::spawn(move || function.call::<()>(()));
}
