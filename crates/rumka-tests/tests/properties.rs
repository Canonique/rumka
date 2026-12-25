// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! Properties that hold for every value and every text. Failures are kept in
//! `properties.regressions` next to this file and tried first.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use proptest::prelude::*;
use proptest::test_runner::FileFailurePersistence;
use rumka::{ErrorKind, Function, Interpreter};

/// `cases` of a property, unless `PROPTEST_CASES` says otherwise, as CI does under
/// the tools that are slow.
fn config(cases: u32) -> ProptestConfig {
    let cases = if std::env::var_os("PROPTEST_CASES").is_some() {
        ProptestConfig::default().cases
    } else {
        cases
    };
    ProptestConfig {
        cases,
        failure_persistence: Some(Box::new(FileFailurePersistence::WithSource("regressions"))),
        ..ProptestConfig::default()
    }
}

/// A text Umka can hold.
fn text() -> impl Strategy<Value = String> {
    "[^\0]{0,40}"
}

type Record = (i64, u64, bool, String, Vec<String>, BTreeMap<String, i32>);

fn record() -> impl Strategy<Value = Record> {
    (
        any::<i64>(),
        any::<u64>(),
        any::<bool>(),
        text(),
        prop::collection::vec(text(), 0..8),
        prop::collection::btree_map(text(), any::<i32>(), 0..8),
    )
}

/// The fields of [`Record`], and a function that sends one through the host and
/// back.
const RECORD: &str = r"
    type R = struct { a: int; b: uint; c: bool; d: str; e: []str; f: map[str]int32 }
    fn host(r: R): R
    fn direct*(r: R): R { gc(); return r }
    fn through*(r: R): R { s := host(r); gc(); return s }
    fn many*(rs: []R): []R {
        out := []R{}
        for _, r in rs { out = append(out, host(r)) }
        gc()
        return out
    }
";

proptest! {
    #![proptest_config(config(64))]

    #[test]
    fn a_value_comes_back_as_it_went(value in record(), values in prop::collection::vec(record(), 0..5)) {
        let interpreter = Interpreter::builder()
            .register("host", |r: Record| r)
            .compile("main.um", RECORD)
            .expect("compiles");
        for name in ["direct", "through"] {
            let back: Record = interpreter.call(name, (value.clone(),)).expect("runs");
            prop_assert_eq!(&back, &value);
        }
        let back: Vec<Record> = interpreter.call("many", (values.clone(),)).expect("runs");
        prop_assert_eq!(back, values);
        prop_assert_eq!(interpreter.pinned_values(), 0);
    }

    #[test]
    fn reals_keep_their_bits(value in any::<u64>().prop_map(f64::from_bits), narrow in any::<u32>().prop_map(f32::from_bits)) {
        let interpreter = Interpreter::new(
            "main.um",
            "fn wide*(x: real): real { return x }\nfn narrow*(x: real32): real32 { return x }",
        )
        .expect("compiles");
        let back: f64 = interpreter.call("wide", (value,)).expect("runs");
        prop_assert!(back.to_bits() == value.to_bits() || value.is_nan() && back.is_nan());
        let back: f32 = interpreter.call("narrow", (narrow,)).expect("runs");
        prop_assert!(back.to_bits() == narrow.to_bits() || narrow.is_nan() && back.is_nan());
    }

    #[test]
    fn an_integer_is_taken_or_refused_never_cut(value in any::<i64>()) {
        let interpreter = Interpreter::new("main.um", "fn f*(x: int16): int16 { return x }")
            .expect("compiles");
        match interpreter.call::<i64>("f", (value,)) {
            Ok(back) => prop_assert_eq!(back, value),
            Err(error) => {
                prop_assert_eq!(error.kind(), ErrorKind::Conversion);
                prop_assert!(i16::try_from(value).is_err());
            }
        }
        prop_assert!(!interpreter.is_terminated());
    }

    #[test]
    fn a_host_function_gets_exactly_what_the_program_passed(
        calls in prop::collection::vec((any::<i64>(), text(), any::<bool>(), prop::collection::vec(any::<i64>(), 0..6)), 1..6),
    ) {
        type Arguments = (i64, String, bool, Vec<i64>);
        let seen: Rc<RefCell<Vec<Arguments>>> = Rc::default();
        let record = Rc::clone(&seen);
        let interpreter = Interpreter::builder()
            .register("seen", move |a: i64, b: String, c: bool, d: Vec<i64>| {
                record.borrow_mut().push((a, b, c, d));
            })
            .compile(
                "main.um",
                "fn seen(a: int, b: str, c: bool, d: []int)\n\
                 fn f*(a: int, b: str, c: bool, d: []int) { seen(a, b, c, d) }",
            )
            .expect("compiles");
        for (a, b, c, d) in &calls {
            interpreter.call::<()>("f", (*a, b.as_str(), *c, d.clone())).expect("runs");
        }
        prop_assert_eq!(&*seen.borrow(), &calls);
    }
}

/// Pieces that make texts the compiler reads far into. Too few of them fit in a
/// program to reach the known overflow of the code generator, which the tests of
/// `faults` cover.
const PIECES: &[&str] = &[
    "fn ",
    "main",
    "()",
    "{",
    "}",
    "(",
    ")",
    "[",
    "]",
    "var ",
    "type ",
    "const ",
    "import ",
    "struct",
    "interface",
    "map",
    "enum",
    "fiber",
    "if ",
    "else ",
    "for ",
    "switch ",
    "case ",
    "return ",
    "break",
    "continue",
    "x",
    "y",
    "int",
    "str",
    "real",
    "any",
    "null",
    "true",
    "1",
    "2.5",
    "'c'",
    "\"s\"",
    " := ",
    " = ",
    ": ",
    ", ",
    "; ",
    "\n",
    "+",
    "-",
    "*",
    "/",
    "%",
    "==",
    "!=",
    "<",
    "&&",
    "||",
    "!",
    "?",
    "^",
    "&",
    ".",
    "..",
    "::",
    "|",
    "in ",
    "printf",
    "len",
    "append",
    "make",
    "std",
    "\"std.um\"",
    "h",
    "/*",
    "*/",
    "//",
    "\"",
    "'",
    "\\",
];

proptest! {
    #![proptest_config(ProptestConfig { fork: true, timeout: 20_000, ..config(512) })]

    #[test]
    fn no_text_makes_the_library_panic(pieces in prop::collection::vec(prop::sample::select(PIECES), 0..60)) {
        let source = pieces.concat();
        let lines = source.lines().count();
        let result = Interpreter::builder()
            .stack_size(4096)
            .register("h", |_: i64| ())
            .compile("main.um", &source);
        match result {
            Ok(interpreter) => {
                for warning in interpreter.warnings() {
                    prop_assert!(warning.location.line as usize <= lines + 1, "{warning}");
                }
            }
            Err(error) => {
                prop_assert!(!error.to_string().is_empty());
                if let Some(location) = error.location().filter(|at| at.file == "main.um") {
                    prop_assert!(location.line as usize <= lines + 1, "{error} in {source:?}");
                }
            }
        }
    }
}

const COUNTERS: &str = r#"
    fn counter*(): fn (): int {
        n := new(int)
        return fn (): int |n| { n^ += 1; return n^ }
    }
    fn garbage*(count: int) {
        for i := 0; i < count; i++ {
            x := []str{sprintf("%d", i)}
            y := map[str][]str{x[0]: x}
        }
        gc()
    }
"#;

#[derive(Clone, Debug)]
enum Step {
    Make,
    Clone(usize),
    Drop(usize),
    Call(usize),
    Garbage(u8),
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        Just(Step::Make),
        any::<usize>().prop_map(Step::Clone),
        any::<usize>().prop_map(Step::Drop),
        any::<usize>().prop_map(Step::Call),
        any::<u8>().prop_map(Step::Garbage),
    ]
}

proptest! {
    #![proptest_config(config(64))]

    /// Handles of program values made, cloned, called and dropped in any order
    /// keep each value alive as long as a handle is, and no longer.
    #[test]
    fn reference_counts_balance(steps in prop::collection::vec(step(), 0..80)) {
        let interpreter = Interpreter::new("main.um", COUNTERS).expect("compiles");
        // Each handle with the number of its counter.
        let mut handles: Vec<(Function, usize)> = Vec::new();
        let mut counts: Vec<i64> = Vec::new();
        for step in steps {
            match step {
                Step::Make => {
                    let function: Function = interpreter.call("counter", ()).expect("runs");
                    handles.push((function, counts.len()));
                    counts.push(0);
                }
                Step::Garbage(count) => {
                    interpreter.call::<()>("garbage", (count,)).expect("runs");
                }
                Step::Clone(_) | Step::Drop(_) | Step::Call(_) if handles.is_empty() => {}
                Step::Clone(at) => {
                    let pair = handles[at % handles.len()].clone();
                    handles.push(pair);
                }
                Step::Drop(at) => {
                    let at = at % handles.len();
                    handles.swap_remove(at);
                }
                Step::Call(at) => {
                    let (function, counter) = &handles[at % handles.len()];
                    counts[*counter] += 1;
                    prop_assert_eq!(function.call::<i64>(()).expect("alive"), counts[*counter]);
                }
            }
        }
        drop(handles);
        prop_assert_eq!(interpreter.pinned_values(), 0);
    }
}
