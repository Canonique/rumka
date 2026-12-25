// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! What a host pays for: starting an interpreter, compiling, calls in both
//! directions and values crossing.

// The macros of criterion declare functions without documentation.
#![allow(missing_docs)]

use std::fmt::Write;
use std::hint::black_box;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use rumka::{Function, Interpreter};

const PROGRAM: &str = r"
    fn host(x: int): int
    fn add*(a, b: int): int { return a + b }
    fn loop_host*(n: int): int {
        sum := 0
        for i := 0; i < n; i++ { sum = host(sum) }
        return sum
    }
    fn ints*(x: []int): []int { return x }
    fn str_of*(s: str): str { return s }
    fn strs*(x: []str): []str { return x }
";

fn interpreter() -> Interpreter {
    Interpreter::builder()
        .register("host", |x: i64| x + 1)
        .compile("main.um", PROGRAM)
        .expect("compiles")
}

fn benches(c: &mut Criterion) {
    c.bench_function("start an interpreter with an empty program", |b| {
        b.iter(|| Interpreter::new("main.um", "fn main() {}").expect("compiles"));
    });

    let mut source = String::new();
    for n in 0..200 {
        writeln!(
            source,
            "fn f{n}(x: int): str {{ if x > {n} {{ return \"big\" }}; return sprintf(\"%d\", x) }}"
        )
        .expect("a String");
    }
    c.bench_function("compile 200 functions", |b| {
        b.iter(|| Interpreter::new("main.um", black_box(&source)).expect("compiles"));
    });

    let program = interpreter();
    c.bench_function("call into Umka by name", |b| {
        b.iter(|| {
            program
                .call::<i64>("add", (black_box(1), black_box(2)))
                .expect("runs")
        });
    });
    let add: Function = program.function("add").expect("there is one");
    c.bench_function("call into Umka by handle", |b| {
        b.iter(|| add.call::<i64>((black_box(1), black_box(2))).expect("runs"));
    });
    c.bench_function("1000 calls of a Rust closure", |b| {
        b.iter(|| {
            program
                .call::<i64>("loop_host", (black_box(1000),))
                .expect("runs")
        });
    });

    let ints: Vec<i64> = (0..1000).collect();
    c.bench_function("[]int of 1000 there and back", |b| {
        b.iter_batched(
            || ints.clone(),
            |ints| program.call::<Vec<i64>>("ints", (ints,)).expect("runs"),
            BatchSize::SmallInput,
        );
    });
    let long = "x".repeat(1 << 16);
    c.bench_function("str of 64 KiB there and back", |b| {
        b.iter(|| {
            program
                .call::<String>("str_of", (black_box(long.as_str()),))
                .expect("runs")
        });
    });
    let strs: Vec<String> = (0..100).map(|n| format!("item {n}")).collect();
    c.bench_function("[]str of 100 there and back", |b| {
        b.iter_batched(
            || strs.clone(),
            |strs| program.call::<Vec<String>>("strs", (strs,)).expect("runs"),
            BatchSize::SmallInput,
        );
    });
}

criterion_group!(group, benches);
criterion_main!(group);
