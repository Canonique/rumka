// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! Many interpreters, what keeps them and their values alive, and the limits of a
//! program.

use std::cell::{Cell, OnceCell, RefCell};
use std::ops::ControlFlow;
use std::rc::{Rc, Weak};
use std::thread;

use rumka::{Context, Error, ErrorKind, Function, HookEvent, Interpreter, Value};

const PROGRAM: &str = r#"
    type Node = struct { name: str; next: []^Node }

    fn build*(n: int): str {
        var last: ^Node
        for i := 0; i < n; i++ {
            node := new(Node)
            node.name = sprintf("node %d", i)
            node.next = []^Node{node, last}
            last = node
        }
        return last.name
    }

    fn counter*(): fn (): int {
        count := new(int)
        return fn (): int |count| { count^ += 1; return count^ }
    }
"#;

/// Fewer rounds under an emulator that is dozens of times as slow.
fn rounds(count: usize) -> usize {
    if std::env::var_os("RUMKA_SLOW_TESTS").is_some() {
        count / 10 + 1
    } else {
        count
    }
}

#[test]
fn one_interpreter_after_another_frees_what_it_holds() {
    let alive = Rc::new(());
    for _ in 0..rounds(300) {
        let held = Rc::clone(&alive);
        let interpreter = Interpreter::builder()
            .module("m.um", "fn twice*(x: int): int { return 2 * x }")
            .register("host", move || {
                let _ = &held;
            })
            .compile(
                "main.um",
                "import \"m.um\"\nfn host()\nfn main() { host() }",
            )
            .expect("compiles");
        interpreter.run().expect("runs");
    }
    assert_eq!(Rc::strong_count(&alive), 1);
}

/// A host function that keeps a function of its own interpreter does not keep the
/// interpreter alive.
#[test]
fn a_host_function_holding_a_function_of_the_program_is_no_cycle() {
    let alive = Rc::new(());
    let kept: Rc<RefCell<Option<Function>>> = Rc::default();
    {
        let held = Rc::clone(&alive);
        let slot = Rc::clone(&kept);
        let store = Rc::clone(&kept);
        let interpreter = Interpreter::builder()
            .register("keep", move |f: Function| {
                let _ = (&held, &slot);
                *store.borrow_mut() = Some(f);
            })
            .compile(
                "main.um",
                "fn keep(f: fn (): int)\nfn one(): int { return 1 }\nfn main() { keep(one) }",
            )
            .expect("compiles");
        interpreter.run().expect("runs");
        let function = kept.borrow().clone().expect("kept");
        assert_eq!(function.call::<i64>(()).expect("alive"), 1);
    }
    assert_eq!(Rc::strong_count(&alive), 1);
    let function = kept.borrow_mut().take().expect("kept");
    let error = function.call::<i64>(()).expect_err("gone");
    assert_eq!(error.kind(), ErrorKind::Terminated);
}

#[test]
fn several_interpreters_at_once_on_several_threads() {
    thread::scope(|scope| {
        for thread in 0..8 {
            scope.spawn(move || {
                let interpreter = Interpreter::builder()
                    .register("own", move || thread)
                    .compile(
                        "main.um",
                        &format!("fn own(): int\nfn id*(): int {{ return own() }}\n{PROGRAM}"),
                    )
                    .expect("compiles");
                for _ in 0..rounds(50) {
                    assert_eq!(interpreter.call::<i64>("id", ()).expect("runs"), thread);
                    let name: String = interpreter.call("build", (200,)).expect("runs");
                    assert_eq!(name, "node 199");
                }
            });
        }
    });
}

/// Calls that allocate cycles do not let the heap grow without end.
#[test]
fn the_memory_of_many_calls_is_collected() {
    let interpreter = Interpreter::new("main.um", PROGRAM).expect("compiles");
    let run = |times: usize| {
        for _ in 0..times {
            let _: String = interpreter.call("build", (100,)).expect("runs");
        }
        interpreter.memory_usage()
    };
    let early = run(rounds(500));
    let late = run(rounds(5000));
    assert!(late < 2 * early + (1 << 22), "{early} then {late}");
    assert_eq!(interpreter.pinned_values(), 0);
}

#[test]
fn handles_pin_what_they_hold_and_let_it_go() {
    let interpreter = Interpreter::new("main.um", PROGRAM).expect("compiles");
    let mut functions = Vec::new();
    for _ in 0..rounds(200) {
        let function: Function = interpreter.call("counter", ()).expect("runs");
        assert_eq!(function.call::<i64>(()).expect("runs"), 1);
        functions.push(function.clone());
        functions.push(function);
    }
    // Enough garbage for the collector to run while the handles are held.
    for _ in 0..rounds(2000) {
        let _: String = interpreter.call("build", (100,)).expect("runs");
    }
    for pair in functions.chunks(2) {
        assert_eq!(pair[0].call::<i64>(()).expect("still there"), 2);
        assert_eq!(pair[1].call::<i64>(()).expect("the same one"), 3);
    }
    assert!(interpreter.pinned_values() > 0);
    drop(functions);
    assert_eq!(interpreter.pinned_values(), 0);
}

/// A value the host holds in Rust does not depend on the interpreter.
#[test]
fn values_outlive_the_interpreter() {
    let value: Value = {
        let interpreter = Interpreter::new(
            "main.um",
            "fn f*(): map[str][]str { return {\"a\": {\"b\", \"c\"}} }",
        )
        .expect("compiles");
        interpreter.call("f", ()).expect("runs")
    };
    assert_eq!(
        value,
        Value::Map(vec![(
            Value::Str("a".into()),
            Value::Array(vec![Value::Str("b".into()), Value::Str("c".into())])
        )])
    );
}

#[test]
fn a_hook_stops_a_program_that_calls_functions() {
    let calls = Rc::new(Cell::new(0_u32));
    let count = Rc::clone(&calls);
    let interpreter = Interpreter::builder()
        .hook(move |info| {
            if info.event == HookEvent::Call {
                count.set(count.get() + 1);
            }
            if count.get() > 1000 {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })
        .compile("main.um", "fn step() {}\nfn main() { for true { step() } }")
        .expect("compiles");
    let error = interpreter.run().expect_err("interrupted");
    assert_eq!(error.kind(), ErrorKind::Interrupted);
    assert_eq!(calls.get(), 1001);
    assert!(interpreter.is_terminated());
}

/// The limitation that the documentation states: a loop without calls never
/// reaches the hook.
#[test]
fn a_hook_does_not_see_a_loop_without_calls() {
    let events = Rc::new(Cell::new(0_u32));
    let count = Rc::clone(&events);
    let interpreter = Interpreter::builder()
        .hook(move |_| {
            count.set(count.get() + 1);
            ControlFlow::Continue(())
        })
        .compile("main.um", "fn main() { for i := 0; i < 1000000; i++ {} }")
        .expect("compiles");
    interpreter.run().expect("runs");
    // Entering and leaving `main`, and no more.
    assert!(events.get() <= 2, "{}", events.get());
}

#[test]
fn a_hook_stops_a_program_inside_a_nested_call() {
    let interpreter = Interpreter::builder()
        .register_with_context("again", |context: &Context<'_>| {
            context.call::<()>("spin", ())
        })
        .hook(|info| {
            if info.function == "stop" {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })
        .compile(
            "main.um",
            "fn again()\nfn stop() {}\nfn spin*() { stop() }\nfn main() { again() }",
        )
        .expect("compiles");
    let error = interpreter.run().expect_err("interrupted");
    assert_eq!(error.kind(), ErrorKind::Interrupted);
}

#[test]
fn the_stack_of_a_program_has_bounds() {
    for slots in [0, 4095, (1 << 24) + 1, u32::MAX] {
        let error = Interpreter::builder()
            .stack_size(slots)
            .compile("main.um", "fn main() {}")
            .expect_err("out of bounds");
        assert_eq!(error.kind(), ErrorKind::Refused, "{slots}");
    }
    let source = "fn deep*(n: int): int { if n == 0 { return 0 }; return deep(n - 1) }";
    let small = Interpreter::builder()
        .stack_size(4096)
        .compile("main.um", source)
        .expect("compiles");
    let error = small.call::<i64>("deep", (10_000,)).expect_err("too deep");
    assert_eq!(error.kind(), ErrorKind::Runtime);
    assert_eq!(error.message(), "Stack overflow");

    let large = Interpreter::builder()
        .stack_size(1 << 21)
        .compile("main.um", source)
        .expect("compiles");
    assert_eq!(large.call::<i64>("deep", (10_000,)).expect("fits"), 0);
}

/// Values larger than the stack that is left, as arguments and as results.
#[test]
fn a_large_value_on_a_small_stack_is_an_error() {
    let source = "fn take*(x: [100000]int): int { return x[0] }\n\
                  fn give*(): [100000]int { var x: [100000]int; return x }";
    let interpreter = Interpreter::builder()
        .stack_size(4096)
        .compile("main.um", source)
        .expect("compiles");
    let error = interpreter
        .call::<i64>("take", (vec![1_i64; 100_000],))
        .expect_err("too large");
    assert_eq!(
        error.message(),
        "there is no room on the Umka stack for the arguments"
    );

    let interpreter = Interpreter::builder()
        .stack_size(4096)
        .compile("main.um", source)
        .expect("compiles");
    let error = interpreter
        .call::<Vec<i64>>("give", ())
        .expect_err("too large");
    assert_eq!(error.message(), "Stack overflow");
}

/// What `Debug` shows of an interpreter and its settings.
#[test]
fn debug_output_names_the_settings_and_the_state() {
    let builder = Interpreter::builder().stack_size(4096).args(["a"]);
    let shown = format!("{builder:?}");
    assert!(shown.starts_with("Builder { stack_size: 4096"), "{shown}");
    let interpreter = builder.compile("main.um", "fn main() {}").unwrap();
    assert_eq!(
        format!("{interpreter:?}"),
        "Interpreter { terminated: false, .. }"
    );
    let function = interpreter.function("main").unwrap();
    assert_eq!(function.name(), Some("main"));
    assert_eq!(function.signature().as_deref(), Some("fn ()"));
    drop(interpreter);
    assert_eq!(function.signature(), None);
}

/// A hook hears of a fiber being resumed, not only of calls and returns.
#[test]
fn a_hook_hears_of_fibers() {
    let events: Rc<RefCell<Vec<(HookEvent, i32)>>> = Rc::default();
    let out = Rc::clone(&events);
    let interpreter = Interpreter::builder()
        .hook(move |info| {
            out.borrow_mut().push((info.event, info.fiber));
            ControlFlow::Continue(())
        })
        .compile(
            "main.um",
            "fn main() { child := make(fiber, fn () {}); resume(child) }",
        )
        .unwrap();
    interpreter.run().unwrap();
    let events = events.borrow();
    assert!(
        events.iter().any(|(event, _)| *event == HookEvent::Resume),
        "{events:?}"
    );
}

/// A host function may run the whole program again from inside a run of it.
#[test]
fn a_program_can_be_run_from_inside_its_own_run() {
    let interpreter: Rc<OnceCell<Weak<Interpreter>>> = Rc::default();
    let depth = Rc::new(Cell::new(0));
    let (inside, level) = (Rc::clone(&interpreter), Rc::clone(&depth));
    let outer = Rc::new(
        Interpreter::builder()
            .register("again", move || -> Result<(), Error> {
                level.set(level.get() + 1);
                if level.get() < 4 {
                    let interpreter = inside.get().and_then(Weak::upgrade).expect("alive");
                    interpreter.run()?;
                }
                Ok(())
            })
            .compile(
                "main.um",
                "fn again()\nvar seen: []str\nfn main() { s := []str{\"a\", \"b\"}; seen = append(seen, s[0]); again(); seen = append(seen, s[1]) }\nfn entries*(): int { return len(seen) }",
            )
            .unwrap(),
    );
    interpreter.set(Rc::downgrade(&outer)).expect("set once");

    outer.run().unwrap();
    assert_eq!(depth.get(), 4);
    // Four runs, one inside the other, share the globals: two entries each.
    assert_eq!(outer.call::<i64>("entries", ()).unwrap(), 8);
    outer.run().unwrap();
    assert_eq!(depth.get(), 5);
    assert_eq!(outer.call::<i64>("entries", ()).unwrap(), 10);
}
