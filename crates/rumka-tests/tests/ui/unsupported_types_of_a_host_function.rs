// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

fn main() {
    let builder = rumka::Interpreter::builder();
    let builder = builder.register("file", |_: std::fs::File| ());
    let _ = builder.register("path", || std::path::PathBuf::new());
}
