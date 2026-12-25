// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

fn build() -> rumka::Builder {
    let mut calls = 0;
    rumka::Interpreter::builder().register("tick", move || calls += 1).register("tock", || calls)
}

fn borrowed() -> rumka::Builder {
    let name = String::from("x");
    let name = &name;
    rumka::Interpreter::builder().register("name", move || name.clone())
}

fn main() {}
