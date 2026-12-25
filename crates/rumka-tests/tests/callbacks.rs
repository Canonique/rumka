// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! Host functions of every shape, and calls back into the program from them.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use insta::assert_snapshot;
use rumka::{Char, Context, ErrorKind, Function, Interpreter, Value};
use rumka_tests::report;

fn compile(builder: rumka::Builder, source: &str) -> Interpreter {
    builder.compile("main.um", source).unwrap()
}

#[test]
fn no_parameters_and_no_result() {
    let calls = Rc::new(Cell::new(0));
    let count = Rc::clone(&calls);
    let interpreter = compile(
        Interpreter::builder().register("tick", move || count.set(count.get() + 1)),
        "fn tick()\nfn main() { tick(); tick() }",
    );
    interpreter.run().unwrap();
    assert_eq!(calls.get(), 2);
}

#[test]
fn twelve_parameters() {
    let interpreter = compile(
        Interpreter::builder().register(
            "f",
            |a: i8,
             b: i16,
             c: i32,
             d: i64,
             e: u8,
             f: u16,
             g: u32,
             h: u64,
             i: bool,
             j: Char,
             k: f32,
             l: f64| {
                format!(
                    "{a} {b} {c} {d} {e} {f} {g} {h} {i} {} {k} {l}",
                    j.0 as char
                )
            },
        ),
        "fn f(a: int8, b: int16, c: int32, d: int, e: uint8, f: uint16, g: uint32, h: uint, i: bool, j: char, k: real32, l: real): str\n\
         fn g*(): str { return f(-1, -2, -3, -4, 1, 2, 3, 4, true, 'x', 1.5, 2.25) }",
    );
    assert_eq!(
        interpreter.call::<String>("g", ()).unwrap(),
        "-1 -2 -3 -4 1 2 3 4 true x 1.5 2.25"
    );
}

#[test]
fn every_scalar_result() {
    let interpreter = compile(
        Interpreter::builder()
            .register("i8", || -8_i8)
            .register("u64", || u64::MAX)
            .register("b", || true)
            .register("c", || Char(b'c'))
            .register("r32", || 0.5_f32)
            .register("r", || -0.25_f64)
            .register("s", || "text"),
        "fn i8(): int8\nfn u64(): uint\nfn b(): bool\nfn c(): char\nfn r32(): real32\nfn r(): real\nfn s(): str\n\
         fn all*(): str { return sprintf(\"%v %v %v %v %v %v %v\", i8(), u64(), b(), c(), r32(), r(), s()) }",
    );
    assert_eq!(
        interpreter.call::<String>("all", ()).unwrap(),
        "-8 18446744073709551615 true 'c' 0.5 -0.25 \"text\""
    );
}

#[test]
fn composite_parameters_and_results() {
    let interpreter = compile(
        Interpreter::builder()
            .register("sum", |v: Vec<i64>| v.iter().sum::<i64>())
            .register("join", |v: [String; 2]| v.join("+"))
            .register("words", |text: String| {
                text.split(' ').map(str::to_owned).collect::<Vec<_>>()
            })
            .register("pair", |a: i64| (a, format!("<{a}>")))
            .register("table", |v: Vec<String>| {
                v.into_iter()
                    .enumerate()
                    .map(|(i, s)| (s, i))
                    .collect::<HashMap<_, _>>()
            })
            .register("names", |m: BTreeMap<String, i64>| {
                m.into_keys().collect::<Vec<_>>()
            })
            .register("fixed", || [[1_u8, 2], [3, 4]]),
        r#"
fn sum(v: []int): int
fn join(v: [2]str): str
fn words(text: str): []str
fn pair(a: int): (int, str)
fn table(v: []str): map[str]uint
fn names(m: map[str]int): []str
fn fixed(): [2][2]uint8

fn all*(): str {
    w := words("a b c")
    n, s := pair(7)
    t := table(w)
    k := names(map[str]int{"z": 1, "y": 2})
    return sprintf("%v %v %v %v %v %v %v %v", sum([]int{1, 2, 3}), join([2]str{"l", "r"}), w, n, s, t, k, fixed())
}
"#,
    );
    assert_snapshot!(interpreter.call::<String>("all", ()).unwrap());
}

#[test]
fn a_structured_result_replaces_the_variable_it_is_assigned_to() {
    let interpreter = compile(
        Interpreter::builder().register("grow", |v: Vec<String>| {
            let mut v = v;
            v.push("more".to_owned());
            v
        }),
        "fn grow(v: []str): []str\n\
         fn f*(): []str { v := []str{}; for i := 0; i < 50; i++ { v = grow(v); gc() }; return v }",
    );
    assert_eq!(
        interpreter.call::<Vec<String>>("f", ()).unwrap(),
        vec!["more"; 50]
    );
}

#[test]
fn a_closure_of_the_program_as_an_argument() {
    let interpreter = compile(
        Interpreter::builder().register("twice", |f: Function, x: i64| {
            f.call::<i64>((f.call::<i64>((x,))?,))
        }),
        "fn twice(f: fn (x: int): int, x: int): int\n\
         fn g*(k: int): int { return twice(fn (x: int): int |k| { return x * k }, 1) }",
    );
    assert_eq!(interpreter.call::<i64>("g", (3,)).unwrap(), 9);
    assert_eq!(interpreter.pinned_values(), 0);
}

#[test]
fn a_closure_kept_and_called_later() {
    let kept: Rc<RefCell<Vec<Function>>> = Rc::default();
    let store = Rc::clone(&kept);
    let interpreter = compile(
        Interpreter::builder().register("on", move |f: Function| store.borrow_mut().push(f)),
        r#"
fn on(f: fn (): str)
fn main() {
    for i, name in []str{"a", "b", "c"} {
        label := sprintf("%s%d", name, i)
        on(fn (): str |label| { gc(); return label })
    }
}
"#,
    );
    interpreter.run().unwrap();
    assert_eq!(interpreter.pinned_values(), 3);
    let results: Vec<String> = kept.borrow().iter().map(|f| f.call(()).unwrap()).collect();
    assert_eq!(results, ["a0", "b1", "c2"]);
    kept.borrow_mut().clear();
    assert_eq!(interpreter.pinned_values(), 0);
}

#[test]
fn what_a_closure_captured_outlives_the_collector() {
    let interpreter = Interpreter::new(
        "main.um",
        r#"
fn build*(): fn (): str {
    parts := []str{}
    m := map[str][]str{}
    for i := 0; i < 20; i++ { parts = append(parts, sprintf("%d", i)) }
    m["all"] = parts
    return fn (): str |parts, m| { s := ""; for _, p in m["all"] { s += p }; return s + parts[19] }
}
fn churn*() { for i := 0; i < 20000; i++ { x := []str{sprintf("garbage %d", i)} }; gc() }
"#,
    )
    .unwrap();
    let f: Function = interpreter.call("build", ()).unwrap();
    let expected: String = f.call(()).unwrap();
    interpreter.call::<()>("churn", ()).unwrap();
    assert_eq!(f.call::<String>(()).unwrap(), expected);
}

#[test]
fn a_closure_over_a_receiver_keeps_its_state() {
    // Umka has no method values; a closure that calls the method stands in.
    let interpreter = Interpreter::new(
        "main.um",
        r"
type Counter = struct { n: int }
fn (c: ^Counter) add(k: int): int { c.n += k; return c.n }
fn build*(): fn (k: int): int {
    c := new(Counter)
    return fn (k: int): int |c| { return c.add(k) }
}
",
    )
    .unwrap();
    let add: Function = interpreter.call("build", ()).unwrap();
    assert_eq!(add.call::<i64>((2,)).unwrap(), 2);
    assert_eq!(add.call::<i64>((3,)).unwrap(), 5);
}

#[test]
fn a_host_function_as_a_value() {
    let interpreter = compile(
        Interpreter::builder().register("double", |x: i64| 2 * x),
        "fn double(x: int): int\nfn get*(): fn (x: int): int { return double }",
    );
    let double: Function = interpreter.call("get", ()).unwrap();
    assert_eq!(double.call::<i64>((21,)).unwrap(), 42);
}

#[test]
fn a_function_passed_back_in() {
    let interpreter = Interpreter::new(
        "main.um",
        "type F = fn (x: int): int\n\
         fn adder*(k: int): F { return fn (x: int): int |k| { return x + k } }\n\
         fn apply*(f: F, x: int): int { return f(x) }\n\
         fn all*(fs: []F): int { s := 0; for _, f in fs { s += f(1) }; return s }\n\
         fn square*(x: int): int { return x * x }",
    )
    .unwrap();
    let add: Function = interpreter.call("adder", (10,)).unwrap();
    assert_eq!(interpreter.call::<i64>("apply", (&add, 1)).unwrap(), 11);
    let square = interpreter.function("square").unwrap();
    assert_eq!(interpreter.call::<i64>("apply", (&square, 5)).unwrap(), 25);
    let list = vec![add.clone(), square];
    assert_eq!(interpreter.call::<i64>("all", (list,)).unwrap(), 12);
    assert_eq!(add, add.clone());
}

#[test]
fn context_tells_where_the_call_came_from() {
    let seen: Rc<RefCell<Vec<String>>> = Rc::default();
    let log = Rc::clone(&seen);
    let interpreter = compile(
        Interpreter::builder().register_with_context("here", move |cx: &Context<'_>| {
            let place = cx.location().unwrap();
            let stack: Vec<String> = cx.call_stack().iter().map(ToString::to_string).collect();
            assert!(cx.memory_usage() > 0);
            log.borrow_mut()
                .push(format!("{place} [{}]", stack.join(", ")));
        }),
        "fn here()\nfn inner() {\n    here()\n}\nfn main() {\n    inner()\n    here()\n}",
    );
    interpreter.run().unwrap();
    assert_snapshot!(seen.borrow().join("\n"));
}

#[test]
fn context_calls_back_into_the_program() {
    let interpreter = compile(
        Interpreter::builder()
            .module("lib.um", "fn triple*(x: int): int { return 3 * x }")
            .register_with_context("ask", |cx: &Context<'_>, x: i64| {
                let doubled: i64 = cx.call("double", (x,))?;
                cx.function_in("lib.um", "triple")?.call::<i64>((doubled,))
            }),
        "import \"lib.um\"\n\
         fn ask(x: int): int\n\
         fn double*(x: int): int { return 2 * x + lib::triple(0) }\n\
         fn main() { if ask(7) != 42 { exit(1, \"wrong\") } }",
    );
    interpreter.run().unwrap();
    assert_eq!(interpreter.call::<i64>("ask", (1,)).unwrap(), 6);
}

#[test]
fn recursion_between_host_and_program() {
    let interpreter = compile(
        Interpreter::builder().register_with_context("down", |cx: &Context<'_>, n: i64| {
            if n == 0 {
                return Ok(0);
            }
            cx.call::<i64>("step", (n - 1,)).map(|x| x + 1)
        }),
        "fn down(n: int): int\nfn step*(n: int): int { s := sprintf(\"%d\", n); x := down(n); if s != sprintf(\"%d\", n) { exit(1) }; return x }",
    );
    assert_eq!(interpreter.call::<i64>("step", (40,)).unwrap(), 40);
    // Umka allows 64 nested runs of its virtual machine.
    let error = interpreter.call::<i64>("step", (1000,)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Runtime);
    assert!(error.message().contains("nesting"), "{error}");
    assert!(interpreter.is_terminated());
}

#[test]
fn an_error_of_the_host_names_the_calling_line() {
    let interpreter = compile(
        Interpreter::builder().register("check", |ok: bool| -> Result<(), String> {
            if ok { Ok(()) } else { Err("not ok".to_owned()) }
        }),
        "fn check(ok: bool)\nfn f() {\n    check(true)\n    check(false)\n}\nfn main() {\n    f()\n}",
    );
    let error = interpreter.run().unwrap_err();
    assert_snapshot!(report(&error));
    assert_eq!(
        std::error::Error::source(&error).unwrap().to_string(),
        "not ok"
    );
    assert!(interpreter.is_terminated());
}

#[test]
fn an_error_inside_a_nested_call_comes_out_unchanged() {
    let interpreter = compile(
        Interpreter::builder()
            .register_with_context("run", |cx: &Context<'_>| cx.call::<()>("bad", ())),
        "fn run()\nfn bad*() {\n    var p: ^int\n    p^ = 1\n}\nfn main() {\n    run()\n    exit(9)\n}",
    );
    assert_snapshot!(report(&interpreter.run().unwrap_err()));
}

#[test]
fn a_host_function_that_ignores_a_nested_error_cannot_go_on() {
    let after: Rc<Cell<bool>> = Rc::default();
    let seen = Rc::clone(&after);
    let interpreter = compile(
        Interpreter::builder()
            .register_with_context("run", |cx: &Context<'_>| {
                let _ = cx.call::<()>("bad", ());
                // The interpreter has terminated: no more calls.
                let again = cx.call::<()>("bad", ()).unwrap_err();
                assert_eq!(again.kind(), ErrorKind::Terminated);
            })
            .register("after", move || seen.set(true)),
        "fn run()\nfn after()\nfn bad*() {\n    exit(4, \"inner\")\n}\nfn main() {\n    run()\n    after()\n}",
    );
    let error = interpreter.run().unwrap_err();
    assert_eq!(
        (error.kind(), error.exit_code()),
        (ErrorKind::Exit, Some(4))
    );
    assert!(!after.get());
}

#[test]
fn a_host_error_three_levels_down() {
    let interpreter = compile(
        Interpreter::builder().register_with_context("down", |cx: &Context<'_>, n: i64| {
            if n == 0 {
                Err(rumka::Error::host("bottom"))
            } else {
                cx.call::<()>("step", (n - 1,))
            }
        }),
        "fn down(n: int)\nfn step*(n: int) {\n    down(n)\n}",
    );
    let error = interpreter.call::<()>("step", (3,)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Host);
    assert_eq!(error.to_string(), "main.um:3: bottom");
}

#[test]
fn an_argument_out_of_range_stops_the_program() {
    let interpreter = compile(
        Interpreter::builder().register("small", |_: u8| ()),
        "fn small(x: int)\nfn main() {\n    small(300)\n}",
    );
    assert_snapshot!(report(&interpreter.run().unwrap_err()));
}

#[test]
fn a_result_that_does_not_fit_stops_the_program() {
    let interpreter = compile(
        Interpreter::builder().register("big", || 300_i64),
        "fn big(): uint8\nfn main() {\n    big()\n}",
    );
    assert_snapshot!(report(&interpreter.run().unwrap_err()));
}

#[test]
fn prototypes_that_do_not_fit_are_compile_errors() {
    let message = |source: &str| {
        Interpreter::builder()
            .register("f", |_: String, _: i64| 1.5_f64)
            .compile("main.um", source)
            .unwrap_err()
            .to_string()
    };
    let text = [
        message("fn f(a: str): real\nfn main() {}"),
        message("fn f(a: str, b: int, c: int): real\nfn main() {}"),
        message("fn f(a: int, b: int): real\nfn main() {}"),
        message("fn f(a: str, b: real): real\nfn main() {}"),
        message("fn f(a: str, b: int): int\nfn main() {}"),
        message("fn f(a: str, b: int)\nfn main() {}"),
        message("fn f(a: ^str, b: int): real\nfn main() {}"),
    ];
    assert_snapshot!(text.join("\n"));
}

#[test]
fn a_prototype_in_a_module_and_an_unused_function() {
    let interpreter = compile(
        Interpreter::builder()
            .module(
                "host.um",
                "fn f*(a: int, b: str = \"q\"): int\nfn v*(b: ..str): int",
            )
            .register("f", |a: i64, b: String| a + i64::try_from(b.len()).unwrap())
            .register("v", |b: Vec<String>| i64::try_from(b.len()).unwrap())
            .register("never_declared", |_: i64| ()),
        "import \"host.um\"\nfn g*(): int { return host::f(4) * 100 + host::f(1, \"xy\") * 10 + host::v(\"x\", \"y\") }",
    );
    assert_eq!(interpreter.call::<i64>("g", ()).unwrap(), 532);
}

#[test]
fn values_of_any_shape() {
    let interpreter = compile(
        Interpreter::builder()
            .register("kind", |v: Value| format!("{v:?}"))
            .register("opt", |v: Option<i64>| format!("{v:?}")),
        r#"
type S = struct { a: int; b: []str; p: ^int; q: ^int }
fn kind(v: any): str
fn opt(v: ^int): str
fn show*(): []str {
    p := new(int)
    p^ = 5
    var i: any = 1
    var e: any
    return []str{
        kind(1), kind("s"), kind(2.5), kind(true), kind('c'), kind(uint(3)), kind(e), kind(p),
        kind(S{a: 1, b: []str{"x"}, p: p}), kind(map[str]int{"k": 1}), kind([2]int8{1, 2}), kind(i),
        opt(p), opt(null),
    }
}
"#,
    );
    assert_snapshot!(
        interpreter
            .call::<Vec<String>>("show", ())
            .unwrap()
            .join("\n")
    );
}

#[test]
fn a_hook_cannot_call_and_neither_can_a_conversion() {
    // Covered with custom conversions in `conversions.rs`; here the hook.
    let function: Rc<RefCell<Option<Function>>> = Rc::default();
    let inside = Rc::clone(&function);
    let refused: Rc<RefCell<Option<String>>> = Rc::default();
    let out = Rc::clone(&refused);
    let interpreter = compile(
        Interpreter::builder().hook(move |_| {
            if let Some(f) = inside.borrow().as_ref() {
                *out.borrow_mut() = Some(f.call::<()>(()).unwrap_err().to_string());
            }
            std::ops::ControlFlow::Continue(())
        }),
        "fn f*() {}\nfn main() { f() }",
    );
    *function.borrow_mut() = Some(interpreter.function("f").unwrap());
    interpreter.run().unwrap();
    assert_snapshot!(refused.borrow().as_deref().unwrap());
}

#[test]
fn a_fiber_cannot_be_called_from() {
    let interpreter = compile(
        Interpreter::builder().register_with_context("back", |cx: &Context<'_>| {
            let error = cx.call::<()>("f", ()).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Refused);
            error.to_string()
        }),
        r#"
import "std.um"
fn back(): str
fn f*() {}
fn g*(): str {
    r := new(str)
    child := make(fiber, fn () |r| { r^ = back() })
    resume(child)
    return r^
}
"#,
    );
    assert_snapshot!(interpreter.call::<String>("g", ()).unwrap());
    assert!(!interpreter.is_terminated());
}

#[test]
fn dropping_the_interpreter_inside_a_callback() {
    let slot: Rc<RefCell<Option<Interpreter>>> = Rc::default();
    let inside = Rc::clone(&slot);
    let interpreter = compile(
        Interpreter::builder().register("close", move || {
            drop(inside.borrow_mut().take());
        }),
        "fn close()\nfn f*(): []str { close(); return []str{\"still\", \"here\"} }",
    );
    let f = interpreter.function("f").unwrap();
    *slot.borrow_mut() = Some(interpreter);
    assert_eq!(f.call::<Vec<String>>(()).unwrap(), ["still", "here"]);
    assert!(slot.borrow().is_none());
    let error = f.call::<Vec<String>>(()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Terminated);
    assert_eq!(f.signature(), None);
    let copy = f.clone();
    assert!(format!("{copy:?}").contains("None"));
}

#[test]
fn a_function_held_by_a_host_function_goes_with_the_interpreter() {
    let holder: Rc<RefCell<Option<Function>>> = Rc::default();
    let inside = Rc::clone(&holder);
    let interpreter = compile(
        Interpreter::builder().register("noop", move || {
            let _ = inside.borrow();
        }),
        "fn noop()\nfn build*(): fn (): int { n := 1; return fn (): int |n| { noop(); return n } }",
    );
    let f: Function = interpreter.call("build", ()).unwrap();
    *holder.borrow_mut() = Some(f);
    drop(interpreter);
    drop(holder);
}

#[test]
fn functions_stay_with_their_interpreter() {
    let source =
        "type F = fn (): int\nfn one*(): int { return 1 }\nfn run*(f: F): int { return f() }";
    let a = Interpreter::new("main.um", source).unwrap();
    let b = Interpreter::new("main.um", source).unwrap();
    let one = a.function("one").unwrap();
    assert_eq!(a.call::<i64>("run", (&one,)).unwrap(), 1);
    let error = b.call::<i64>("run", (&one,)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conversion);
    assert_snapshot!(error.to_string());
    assert_ne!(one, b.function("one").unwrap());
    assert!(!b.is_terminated());
}

#[test]
fn a_host_function_may_use_another_interpreter() {
    let other = Interpreter::new("o.um", "fn square*(x: int): int { return x * x }").unwrap();
    let interpreter = compile(
        Interpreter::builder().register("square", move |x: i64| other.call::<i64>("square", (x,))),
        "fn square(x: int): int\nfn f*(x: int): int { return square(square(x)) }",
    );
    assert_eq!(interpreter.call::<i64>("f", (3,)).unwrap(), 81);
}
