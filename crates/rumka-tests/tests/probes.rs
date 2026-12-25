// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! `FromUmka` and `ToUmka` are public traits, so their methods can be called on
//! a value of any type, without `accepts`. Each must then succeed or fail; none
//! may take the memory for something else.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::ffi::CString;
use std::fmt::Write;
use std::rc::Rc;

use insta::assert_snapshot;
use rumka::{
    Char, FromUmka, Function, Interpreter, Kind, ToUmka, TypeRef, Value, ValueMut, ValueRef,
};

/// The types probed, as Umka writes them.
const TYPES: &[&str] = &[
    "int",
    "uint8",
    "bool",
    "char",
    "real32",
    "real",
    "str",
    "[]int",
    "[3]int",
    "[]str",
    "map[str]int",
    "struct { a: int; b: str }",
    "^int",
    "any",
    "fn ()",
    "fiber",
];

thread_local! {
    /// The readers or writers that succeeded on the value last probed.
    static SUCCEEDED: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

fn note<T>(name: &'static str, result: &rumka::Result<T>) {
    if result.is_ok() {
        SUCCEEDED.with_borrow_mut(|names| names.push(name));
    }
}

/// Reads its argument as everything, one way after another.
struct Reader;

impl FromUmka for Reader {
    fn accepts(_: TypeRef<'_>) -> bool {
        true
    }

    fn from_umka(value: ValueRef<'_>) -> rumka::Result<Self> {
        macro_rules! read {
            ($($ty:ty),* $(,)?) => {$(
                note(stringify!($ty), &<$ty>::from_umka(value));
            )*};
        }
        read!(
            (),
            bool,
            Char,
            i8,
            i64,
            u8,
            u64,
            f32,
            f64,
            String,
            CString,
            Vec<i64>,
            [i64; 3],
            HashMap<String, i64>,
            BTreeMap<String, i64>,
            Option<i64>,
            Function,
            (i64,),
            (i64, String),
            Value,
        );
        note("bytes()", &value.bytes());
        note("len()", &value.len());
        note("items()", &value.items());
        note("fields()", &value.fields());
        note("field(\"a\")", &value.field("a"));
        note("field(\"z\")", &value.field("z"));
        note("entries()", &value.entries());
        note("deref()", &value.deref());
        note("function()", &value.function());
        Ok(Reader)
    }
}

/// Writes everything into its target, one after another.
struct Writer;

impl ToUmka for Writer {
    fn accepts(_: TypeRef<'_>) -> bool {
        true
    }

    fn to_umka(&self, target: &mut ValueMut<'_>) -> rumka::Result<()> {
        macro_rules! write {
            ($($value:expr),* $(,)?) => {$(
                note(stringify!($value), &$value.to_umka(target));
            )*};
        }
        write!(
            (),
            true,
            Char(b'c'),
            -1_i64,
            200_u8,
            u64::MAX,
            1.5_f64,
            String::from("text"),
            vec![1_i64, 2],
            [1_i64, 2, 3],
            vec![String::from("s")],
            HashMap::from([(String::from("k"), 1_i64)]),
            BTreeMap::from([(String::from("k"), 2_i64)]),
            Some(7_i64),
            None::<i64>,
            (1_i64,),
            (1_i64, String::from("b")),
            Value::Null,
            Value::Int(4),
            Value::Str("v".into()),
            Value::Array(vec![Value::Int(1)]),
            Value::Map(vec![(Value::Str("k".into()), Value::Int(3))]),
            Value::Struct(vec![("a".into(), Value::Int(1)), ("b".into(), Value::Null)]),
        );
        note("field(\"a\")", &target.field("a").map(drop));
        note("field(\"z\")", &target.field("z").map(drop));
        note("item(0)", &target.item(0).map(drop));
        note("item(9)", &target.item(9).map(drop));
        // Twice over the same memory, as a conversion of a user may do.
        note("text again", &String::from("again").to_umka(target));
        note(
            "map again",
            &HashMap::from([(String::from("m"), 5_i64)]).to_umka(target),
        );
        Ok(())
    }
}

/// An expression of each type that is not the zero value.
fn sample(ty: &str) -> &'static str {
    match ty {
        "int" => "-5",
        "uint8" => "200",
        "bool" => "true",
        "char" => "'c'",
        "real32" | "real" => "1.5",
        "str" => "\"text\"",
        "[]int" => "[]int{1, 2}",
        "[3]int" => "[3]int{1, 2, 3}",
        "[]str" => "[]str{\"s\"}",
        "map[str]int" => "map[str]int{\"k\": 1}",
        "struct { a: int; b: str }" => "T{1, \"b\"}",
        "^int" => "new(int)",
        "any" => "any(7)",
        "fn ()" => "fn () {}",
        "fiber" => "make(fiber, fn () {})",
        other => panic!("no sample of {other}"),
    }
}

fn row(ty: &str) -> String {
    SUCCEEDED.with_borrow_mut(|names| {
        let row = format!("{ty}: {}\n", names.join(", "));
        names.clear();
        row
    })
}

#[test]
fn a_reader_of_the_wrong_type_fails_and_reads_nothing_else() {
    let mut table = String::new();
    for ty in TYPES {
        let source = format!(
            "type T = {ty}\nfn look(v: T)\nfn f*() {{ v := T({}); look(v) }}",
            sample(ty)
        );
        // A scalar conversion is written without the type.
        let source = source.replace("v := T(", "var v: T = (");
        let interpreter = Interpreter::builder()
            .register("look", |_: Reader| {})
            .compile("main.um", &source)
            .unwrap_or_else(|error| panic!("{ty}: {error}"));
        interpreter.call::<()>("f", ()).unwrap();
        table.push_str(&row(ty));
    }
    assert_snapshot!(table);
}

#[test]
fn a_writer_of_the_wrong_type_fails_and_the_value_stays_sound() {
    let mut table = String::new();
    for ty in TYPES {
        let source = format!(
            "type T = {ty}\nfn give(): T\nfn f*(): str {{ v := give(); s := sprintf(\"%v\", v); v = give(); return sprintf(\"%v\", v) }}"
        );
        let interpreter = Interpreter::builder()
            .register("give", || Writer)
            .compile("main.um", &source)
            .unwrap_or_else(|error| panic!("{ty}: {error}"));
        // The program reads what was written, also after a collection.
        let shown = interpreter.call::<String>("f", ());
        table.push_str(&row(ty));
        // What a pointer, a function or a fiber prints differs by run.
        if !matches!(*ty, "^int" | "fn ()" | "fiber") {
            writeln!(table, "  now {}", shown.unwrap()).expect("a String");
        }
    }
    assert_snapshot!(table);
}

#[test]
#[allow(clippy::items_after_statements)] // The type stands by its use.
fn a_fiber_is_a_kind_the_host_cannot_read() {
    let seen: Rc<RefCell<Option<Kind>>> = Rc::default();
    struct Look(Kind);
    impl FromUmka for Look {
        fn accepts(_: TypeRef<'_>) -> bool {
            true
        }
        fn from_umka(value: ValueRef<'_>) -> rumka::Result<Self> {
            Ok(Look(value.ty().kind()))
        }
    }
    let out = Rc::clone(&seen);
    let interpreter = Interpreter::builder()
        .register("look", move |v: Look| *out.borrow_mut() = Some(v.0))
        .compile(
            "main.um",
            "fn look(v: fiber)\nfn f*() { look(make(fiber, fn () {})) }\nfn g*(): fiber { return make(fiber, fn () {}) }",
        )
        .unwrap();
    interpreter.call::<()>("f", ()).unwrap();
    assert_eq!(*seen.borrow(), Some(Kind::Fiber));
    let error = interpreter.call::<Value>("g", ()).unwrap_err();
    assert_snapshot!(error, @"g returns fiber, which cannot be read as rumka::value::Value");
}
