// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! Panics of the host's code, wherever Umka is on the stack: none unwinds into C
//! and none is lost.

use std::any::Any;
use std::cell::Cell;
use std::ops::ControlFlow;
use std::panic::{AssertUnwindSafe, catch_unwind, panic_any};
use std::rc::Rc;

use rumka::{
    Context, ErrorKind, FromUmka, Interpreter, Result, ToUmka, TypeRef, ValueMut, ValueRef,
};

fn payload<R>(run: impl FnOnce() -> R) -> Box<dyn Any + Send> {
    match catch_unwind(AssertUnwindSafe(run)) {
        Ok(_) => panic!("there was no panic"),
        Err(payload) => payload,
    }
}

fn message(payload: &(dyn Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .expect("a text")
}

/// The interpreter after a panic that went through Umka.
fn assert_over(interpreter: &Interpreter) {
    assert!(interpreter.is_terminated());
    let error = interpreter.run().expect_err("it has terminated");
    assert_eq!(error.kind(), ErrorKind::Terminated);
    assert_eq!(interpreter.pinned_values(), 0);
}

#[test]
fn a_panic_of_a_host_function_goes_on_in_the_host() {
    let interpreter = Interpreter::builder()
        .register("boom", |n: i64| -> i64 { panic!("boom {n}") })
        .compile("main.um", "fn boom(n: int): int\nfn main() { boom(7) }")
        .expect("compiles");
    let panic = payload(|| interpreter.run());
    assert_eq!(message(&*panic), "boom 7");
    assert_over(&interpreter);
}

#[test]
fn the_payload_is_the_one_that_was_thrown() {
    #[derive(Debug, PartialEq)]
    struct Code(u32);
    let interpreter = Interpreter::builder()
        .register("boom", || -> () { panic_any(Code(42)) })
        .compile("main.um", "fn boom()\nfn main() { boom() }")
        .expect("compiles");
    let panic = payload(|| interpreter.run());
    assert_eq!(panic.downcast_ref::<Code>(), Some(&Code(42)));
}

/// Program, host, program, host: the panic goes out through both, and what the
/// frames between them own is dropped.
#[test]
fn a_panic_in_a_nested_call_passes_every_level() {
    struct Dropped(Rc<Cell<u32>>);
    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }
    let dropped = Rc::new(Cell::new(0));
    let count = Rc::clone(&dropped);
    let interpreter = Interpreter::builder()
        .register_with_context("outer", move |context: &Context<'_>| -> Result<()> {
            let _guard = Dropped(Rc::clone(&count));
            context.call::<()>("middle", ())
        })
        .register("inner", || -> () { panic!("at the bottom") })
        .compile(
            "main.um",
            "fn outer()\nfn inner()\nfn middle*() { inner() }\nfn main() { outer() }",
        )
        .expect("compiles");
    let panic = payload(|| interpreter.run());
    assert_eq!(message(&*panic), "at the bottom");
    assert_eq!(dropped.get(), 1);
    assert_over(&interpreter);
}

/// A host function may catch the panic of a call it made, but the program that
/// called it does not go on.
#[test]
fn a_host_function_that_catches_a_panic_cannot_go_on() {
    let after = Rc::new(Cell::new(false));
    let reached = Rc::clone(&after);
    let interpreter = Interpreter::builder()
        .register_with_context("outer", |context: &Context<'_>| {
            let _ = catch_unwind(AssertUnwindSafe(|| context.call::<()>("middle", ())));
        })
        .register("inner", || -> () { panic!("caught on the way") })
        .register("after", move || reached.set(true))
        .compile(
            "main.um",
            "fn outer()\nfn inner()\nfn after()\n\
             fn middle*() { inner() }\nfn main() { outer(); after() }",
        )
        .expect("compiles");
    let error = interpreter.run().expect_err("the program was stopped");
    assert!(!after.get(), "{error}");
    assert_over(&interpreter);
}

#[test]
fn a_panic_in_a_fiber() {
    let interpreter = Interpreter::builder()
        .register("boom", || -> () { panic!("in a fiber") })
        .compile(
            "main.um",
            "fn boom()\nfn main() {\n\
             child := make(fiber, fn() { boom() })\n resume(child)\n}",
        )
        .expect("compiles");
    let panic = payload(|| interpreter.run());
    assert_eq!(message(&*panic), "in a fiber");
    assert_over(&interpreter);
}

#[test]
fn a_panic_of_the_hook() {
    let interpreter = Interpreter::builder()
        .hook(|_| -> ControlFlow<()> { panic!("from the hook") })
        .compile("main.um", "fn main() {}")
        .expect("compiles");
    let panic = payload(|| interpreter.run());
    assert_eq!(message(&*panic), "from the hook");
    assert_over(&interpreter);
}

/// A type of the host whose conversions panic.
struct Broken;

impl ToUmka for Broken {
    fn accepts(_: TypeRef<'_>) -> bool {
        true
    }
    fn to_umka(&self, _: &mut ValueMut<'_>) -> Result<()> {
        panic!("writing")
    }
}

impl FromUmka for Broken {
    fn accepts(_: TypeRef<'_>) -> bool {
        true
    }
    fn from_umka(_: ValueRef<'_>) -> Result<Self> {
        panic!("reading")
    }
}

/// A conversion runs before or after the program, so the interpreter goes on.
#[test]
fn a_panic_of_a_conversion_of_a_typed_call() {
    let interpreter = Interpreter::new(
        "main.um",
        "fn f*(a: str, b: []str): []str { return append(b, a) }",
    )
    .expect("compiles");
    // The first argument is made already when the second one panics.
    let panic = payload(|| interpreter.call::<Vec<String>>("f", ("made", Broken)));
    assert_eq!(message(&*panic), "writing");
    let panic = payload(|| interpreter.call::<Broken>("f", ("a", vec!["b"])));
    assert_eq!(message(&*panic), "reading");
    assert!(!interpreter.is_terminated());
    assert_eq!(interpreter.pinned_values(), 0);
    let joined: Vec<String> = interpreter.call("f", ("a", vec!["b"])).expect("goes on");
    assert_eq!(joined, ["b", "a"]);
}

#[test]
fn a_panic_of_a_conversion_of_a_host_function() {
    let parameter = Interpreter::builder()
        .register("take", |_: Broken| ())
        .compile("main.um", "fn take(s: str)\nfn main() { take(\"x\") }")
        .expect("compiles");
    let panic = payload(|| parameter.run());
    assert_eq!(message(&*panic), "reading");
    assert_over(&parameter);

    let result = Interpreter::builder()
        .register("give", || Broken)
        .compile("main.um", "fn give(): str\nfn main() { give() }")
        .expect("compiles");
    let panic = payload(|| result.run());
    assert_eq!(message(&*panic), "writing");
    assert_over(&result);
}

/// An interpreter that went through a panic is freed as any other, and the next
/// one is not affected.
#[test]
fn panics_one_after_another() {
    let alive = Rc::new(());
    for round in 0..50 {
        let held = Rc::clone(&alive);
        let interpreter = Interpreter::builder()
            .register("boom", move |s: String| -> () {
                let _ = &held;
                panic!("{s}")
            })
            .compile(
                "main.um",
                "fn boom(s: str)\nfn main() { s := [3]str{\"a\", \"b\", \"c\"}; boom(s[1] + s[2]) }",
            )
            .expect("compiles");
        let panic = payload(|| interpreter.run());
        assert_eq!(message(&*panic), "bc", "round {round}");
    }
    assert_eq!(Rc::strong_count(&alive), 1);
}
