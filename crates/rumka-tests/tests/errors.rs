// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! Errors at compile time and at run time, with their exact places.

use insta::assert_snapshot;
use rumka::{Error, ErrorKind, Interpreter};
use rumka_tests::{report, run};

fn compile_error(source: &str) -> String {
    report(&Interpreter::new("main.um", source).unwrap_err())
}

fn run_error(source: &str) -> String {
    report(&run(source).unwrap_err())
}

#[test]
fn syntax() {
    assert_snapshot!(compile_error("fn main() {\n    x := (1 + \n}"));
}

#[test]
fn types() {
    assert_snapshot!(compile_error("fn main() {\n    x := 1 + \"a\"\n}"));
}

#[test]
fn unknown_name() {
    assert_snapshot!(compile_error("fn main() {\n\n    nothing()\n}"));
}

#[test]
fn unused_local_is_a_warning() {
    let interpreter = Interpreter::new("main.um", "fn main() {\n    y := 1\n}").unwrap();
    let warnings: Vec<String> = interpreter
        .warnings()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_snapshot!(warnings.join("\n"));
}

#[test]
fn warnings_of_one_compilation_do_not_reach_the_next() {
    Interpreter::new("main.um", "fn main() {\n    y := 1\n}").unwrap();
    assert_eq!(
        Interpreter::new("main.um", "fn main() {}")
            .unwrap()
            .warnings()
            .len(),
        0
    );
}

#[test]
fn imports_from_disk_are_off() {
    assert_snapshot!(compile_error("import \"missing.um\"\nfn main() {}"));
}

#[test]
fn an_error_in_a_module_names_the_module() {
    let error = Interpreter::builder()
        .module("lib.um", "fn f*(): int {\n    return \"one\"\n}")
        .compile("main.um", "import \"lib.um\"\nfn main() { lib::f() }")
        .unwrap_err();
    assert_snapshot!(report(&error));
}

#[test]
fn a_main_file_in_a_folder() {
    let error = Interpreter::new("some/folder/main.um", "fn main() { x }").unwrap_err();
    assert_snapshot!(report(&error));
}

#[test]
fn index_out_of_range() {
    assert_snapshot!(run_error(
        "fn get(a: []int, i: int): int {\n    return a[i]\n}\nfn main() {\n    get([]int{1, 2}, 2)\n}"
    ));
}

#[test]
fn null_pointer() {
    assert_snapshot!(run_error("fn main() {\n    var p: ^int\n    p^ = 1\n}"));
}

#[test]
fn division_by_zero() {
    assert_snapshot!(run_error(
        "fn main() {\n    z := 0\n    printf(\"%d\", 1 / z)\n}"
    ));
}

#[test]
fn an_error_in_a_module_has_the_whole_stack() {
    let interpreter = Interpreter::builder()
        .module("lib.um", "fn inner(i: int) {\n    var a: [1]int\n    a[i] = 1\n}\nfn outer*(i: int) {\n    inner(i)\n}")
        .compile("main.um", "import \"lib.um\"\nfn main() {\n    lib::outer(5)\n}")
        .unwrap();
    assert_snapshot!(report(&interpreter.run().unwrap_err()));
}

#[test]
fn exit_is_told_from_an_error() {
    assert_snapshot!(run_error("fn main() {\n    exit(3, \"enough\")\n}"));
    assert_snapshot!(run_error("fn main() {\n    exit(0)\n}"));
    // The code of a runtime error of Umka, chosen by the program.
    assert_snapshot!(run_error("fn main() {\n    exit(-1, \"mine\")\n}"));
}

#[test]
fn endless_recursion_overflows_the_umka_stack() {
    assert_snapshot!(
        run_error("fn f(n: int): int {\n    return f(n + 1)\n}\nfn main() {\n    f(0)\n}")
            .lines()
            .take(4)
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn a_failed_interpreter_takes_no_more_calls() {
    let interpreter =
        Interpreter::new("main.um", "fn bad*() { exit(2, \"x\") }\nfn good*() {}").unwrap();
    assert!(!interpreter.is_terminated());
    interpreter.call::<()>("good", ()).unwrap();
    let first = interpreter.call::<()>("bad", ()).unwrap_err();
    assert_eq!(first.kind(), ErrorKind::Exit);
    assert!(interpreter.is_terminated());
    for error in [
        interpreter.call::<()>("good", ()).unwrap_err(),
        interpreter.run().unwrap_err(),
    ] {
        assert_eq!(error.kind(), ErrorKind::Terminated);
        assert_snapshot!("terminated", report(&error));
    }
}

#[test]
fn what_the_builder_refuses() {
    let refused = |result: Result<Interpreter, Error>| {
        let error = result.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Refused, "{error}");
        error.to_string()
    };
    let text = [
        refused(Interpreter::new("", "")),
        refused(Interpreter::new("a\0b", "")),
        refused(Interpreter::new("main.um", "fn main() {}\0")),
        refused(Interpreter::new(&"a".repeat(300), "")),
        refused(
            Interpreter::builder()
                .stack_size(100)
                .compile("main.um", ""),
        ),
        refused(
            Interpreter::builder()
                .stack_size(u32::MAX)
                .compile("main.um", ""),
        ),
        refused(Interpreter::builder().args(["a\0"]).compile("main.um", "")),
        refused(Interpreter::builder().module("", "").compile("main.um", "")),
        refused(
            Interpreter::builder()
                .module("m.um", "\0")
                .compile("main.um", ""),
        ),
        refused(
            Interpreter::builder()
                .module("m.um", "")
                .module("m.um", "")
                .compile("main.um", ""),
        ),
        refused(
            Interpreter::builder()
                .module("std.um", "")
                .compile("main.um", ""),
        ),
        refused(
            Interpreter::builder()
                .register("a b", || ())
                .compile("main.um", ""),
        ),
        refused(
            Interpreter::builder()
                .register("f", || ())
                .register("f", || ())
                .compile("main.um", ""),
        ),
        refused(
            Interpreter::builder()
                .register("rtlgetenv", || ())
                .compile("main.um", ""),
        ),
    ];
    assert_snapshot!(text.join("\n"));
}

#[test]
fn a_function_that_is_not_there() {
    let interpreter = Interpreter::builder()
        .module("lib.um", "fn f*() {}")
        .compile("main.um", "import \"lib.um\"\nfn main() { lib::f() }")
        .unwrap();
    interpreter.function_in("lib.um", "f").unwrap();
    let errors = [
        interpreter.function("f").unwrap_err(),
        interpreter.function("a\0").unwrap_err(),
        interpreter.function_in("lib.um", "g").unwrap_err(),
        interpreter.function_in("other.um", "f").unwrap_err(),
        interpreter.function_in("..", "f").unwrap_err(),
        interpreter.function_in("a\0", "f").unwrap_err(),
    ];
    assert!(errors.iter().all(|e| e.kind() == ErrorKind::NotFound));
    // No raw NUL in the snapshot file.
    let text: Vec<String> = errors
        .iter()
        .map(|e| e.to_string().replace('\0', "\\0"))
        .collect();
    assert_snapshot!(text.join("\n"));
}

#[test]
fn errors_are_standard_errors() {
    let error: Box<dyn std::error::Error + Send + Sync> =
        Box::new(Interpreter::new("main.um", "fn").unwrap_err());
    assert!(error.source().is_none());
}
