// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! Converting values both ways, including types of the host's own.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::ffi::{CStr, CString};
use std::rc::Rc;

use insta::assert_snapshot;
use rumka::{
    Char, ErrorKind, FromUmka, Function, Interpreter, Kind, Result, ToUmka, TypeRef, Value,
    ValueMut, ValueRef,
};

/// One identity function per type of the program.
const ECHO: &str = r#"
type Color = enum (uint8) { red; green; blue }
type Point = struct { x, y: int }
type Shape = struct {
    name: str
    points: []Point
    weight: ^real
    tags: map[str]int8
    fixed: [3]char
    extra: any
    color: Color
}
type Empty = struct {}
type Shy = interface { area(): real }

fn eint8*(v: int8): int8 { return v }
fn eint16*(v: int16): int16 { return v }
fn eint32*(v: int32): int32 { return v }
fn eint*(v: int): int { return v }
fn euint8*(v: uint8): uint8 { return v }
fn euint16*(v: uint16): uint16 { return v }
fn euint32*(v: uint32): uint32 { return v }
fn euint*(v: uint): uint { return v }
fn ebool*(v: bool): bool { return v }
fn echar*(v: char): char { return v }
fn ereal32*(v: real32): real32 { return v }
fn ereal*(v: real): real { return v }
fn estr*(v: str): str { return v }
fn eints*(v: []int): []int { return v }
fn estrs*(v: []str): []str { return v }
fn ebytes*(v: []uint8): []uint8 { return v }
fn efixed*(v: [3]int16): [3]int16 { return v }
fn enested*(v: [][]str): [][]str { return v }
fn emap*(v: map[str]int): map[str]int { return v }
fn eintmap*(v: map[int][]str): map[int][]str { return v }
fn epair*(a: int, b: str): (int, str) { return a, b }
fn eshape*(v: Shape): Shape { gc(); return v }
fn eptr*(v: ^int): ^int { return v }
fn eany*(v: any): any { return v }
fn efn*(v: fn (): int): fn (): int { return v }
fn ecolor*(v: Color): Color { return v }
fn eempty*(v: Empty): Empty { return v }
fn vptr*(): ^void { x := new(int); return x }
fn nothing*() {}
fn one*(): int { return 1 }
fn types*(a: int, b: ^[]str, c: map[uint]bool, d: Shape, e: fn (x: int): str, f: Shy, g: any, h: fiber) {}
fn typeof*(v: any): str {
    switch x := type(v) {
        case int: return "int"
        case int8: return "int8"
        case int16: return "int16"
        case int32: return "int32"
        case uint: return "uint"
        case uint8: return "uint8"
        case uint16: return "uint16"
        case uint32: return "uint32"
        case bool: return "bool"
        case char: return "char"
        case real: return "real"
        case real32: return "real32"
        case str: return "str"
    }
    return "other"
}
"#;

fn echo() -> Interpreter {
    Interpreter::new("main.um", ECHO).unwrap()
}

#[test]
fn integers_at_their_limits() {
    let it = echo();
    macro_rules! limits {
        ($($name:literal $ty:ty),*) => {$(
            for value in [<$ty>::MIN, <$ty>::MAX] {
                assert_eq!(it.call::<$ty>($name, (value,)).unwrap(), value);
            }
        )*};
    }
    limits!("eint8" i8, "eint16" i16, "eint32" i32, "eint" i64, "eint" isize,
            "euint8" u8, "euint16" u16, "euint32" u32, "euint" u64, "euint" usize);
}

#[test]
fn numbers_are_range_checked_both_ways() {
    let it = echo();
    let messages = [
        it.call::<i64>("eint8", (128,)).unwrap_err(),
        it.call::<i64>("eint8", (-129_i64,)).unwrap_err(),
        it.call::<i64>("euint", (-1_i64,)).unwrap_err(),
        it.call::<u8>("eint", (256,)).unwrap_err(),
        it.call::<u64>("eint", (-1_i64,)).unwrap_err(),
        it.call::<i64>("euint", (u64::MAX,)).unwrap_err(),
        it.call::<f64>("ereal32", (0.1_f64,)).unwrap_err(),
    ];
    assert!(messages.iter().all(|e| e.kind() == ErrorKind::Conversion));
    assert!(!it.is_terminated());
    let text: Vec<String> = messages.iter().map(ToString::to_string).collect();
    assert_snapshot!(text.join("\n"));
}

#[test]
fn scalars() {
    let it = echo();
    assert!(it.call::<bool>("ebool", (true,)).unwrap());
    assert_eq!(it.call::<Char>("echar", (Char(0xFF),)).unwrap(), Char(0xFF));
    assert_eq!(it.call::<f32>("ereal32", (1.5_f32,)).unwrap(), 1.5);
    assert_eq!(it.call::<f64>("ereal32", (-2.25_f64,)).unwrap(), -2.25);
    assert_eq!(it.call::<f64>("ereal", (0.1_f64,)).unwrap(), 0.1);
    assert_eq!(it.call::<f64>("ereal", (0.5_f32,)).unwrap(), 0.5);
    assert!(it.call::<f64>("ereal", (f64::NAN,)).unwrap().is_nan());
    assert!(
        it.call::<f32>("ereal32", (f32::INFINITY,))
            .unwrap()
            .is_infinite()
    );
    it.call::<()>("nothing", ()).unwrap();
}

/// Found by the fuzz target `values`: Umka checks a real when it is stored, and
/// an infinity is out of range for it.
#[test]
fn an_infinity_passes_through_but_cannot_be_stored() {
    let source = "fn h(x: real): real\n\
                  fn h32(x: real32): real32\n\
                  fn same*(x: real): real { return x }\n\
                  fn same32*(x: real32): real32 { return x }\n\
                  fn stored*(x: real): real { y := x; return y }\n\
                  fn stored32*(x: real32): real32 { y := x; return y }\n\
                  fn host*(x: real): real { return h(x) }\n\
                  fn host32*(x: real32): real32 { return h32(x) }\n";
    let compile = || {
        Interpreter::builder()
            .register("h", |x: f64| x)
            .register("h32", |x: f32| x)
            .compile("main.um", source)
            .unwrap()
    };
    for x in [f64::INFINITY, f64::NEG_INFINITY] {
        let interpreter = compile();
        assert_eq!(interpreter.call::<f64>("same", (x,)).unwrap(), x);
        assert_eq!(interpreter.call::<f64>("same32", (x,)).unwrap(), x);
        assert_eq!(interpreter.call::<f64>("host", (x,)).unwrap(), x);
        for (function, message) in [
            ("stored", "Overflow of real"),
            ("stored32", "Overflow of real32"),
            ("host32", "Overflow of real32"),
        ] {
            let interpreter = compile();
            let error = interpreter.call::<f64>(function, (x,)).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Runtime);
            assert_eq!(error.message(), message);
            assert!(interpreter.is_terminated());
        }
    }
    let interpreter = compile();
    for function in ["same", "same32", "stored", "stored32", "host", "host32"] {
        assert!(
            interpreter
                .call::<f64>(function, (f64::NAN,))
                .unwrap()
                .is_nan()
        );
    }
}

#[test]
fn strings() {
    let it = echo();
    for text in ["", "a", "ünïcödé 🦀", &"long ".repeat(10_000)] {
        assert_eq!(it.call::<String>("estr", (text,)).unwrap(), text);
    }
    let bytes = CString::new(vec![0xFF, 0x80]).unwrap();
    assert_eq!(
        it.call::<CString>("estr", (bytes.as_c_str(),)).unwrap(),
        bytes
    );
    let borrowed: &CStr = &bytes;
    assert_eq!(it.call::<CString>("estr", (borrowed,)).unwrap(), bytes);
    assert_eq!(it.call::<CString>("estr", (bytes.clone(),)).unwrap(), bytes);
    let owned = String::from("owned");
    assert_eq!(it.call::<String>("estr", (&owned,)).unwrap(), owned);
    assert_eq!(it.call::<String>("estr", (owned.clone(),)).unwrap(), owned);

    let errors = [
        it.call::<String>("estr", (bytes,)).unwrap_err(),
        it.call::<String>("estr", ("a\0b",)).unwrap_err(),
    ];
    let text: Vec<String> = errors.iter().map(ToString::to_string).collect();
    assert_snapshot!(text.join("\n"));
}

#[test]
fn arrays() {
    let it = echo();
    let ints: Vec<i64> = (0..1000).collect();
    assert_eq!(it.call::<Vec<i64>>("eints", (&ints,)).unwrap(), ints);
    assert_eq!(
        it.call::<Vec<i64>>("eints", (ints.as_slice(),)).unwrap(),
        ints
    );
    assert_eq!(
        it.call::<Vec<i64>>("eints", (Vec::<i64>::new(),))
            .unwrap()
            .len(),
        0
    );
    assert_eq!(it.call::<[i64; 2]>("eints", ([4_i64, 5],)).unwrap(), [4, 5]);
    assert_eq!(
        it.call::<Vec<u8>>("ebytes", (vec![1_u8, 2],)).unwrap(),
        [1, 2]
    );
    assert_eq!(
        it.call::<[i16; 3]>("efixed", ([1_i16, -2, 3],)).unwrap(),
        [1, -2, 3]
    );
    assert_eq!(
        it.call::<Vec<i16>>("efixed", (vec![1_i16, -2, 3],))
            .unwrap(),
        [1, -2, 3]
    );
    let nested = vec![
        vec!["a".to_owned()],
        vec![],
        vec!["b".to_owned(), String::new()],
    ];
    assert_eq!(
        it.call::<Vec<Vec<String>>>("enested", (&nested,)).unwrap(),
        nested
    );

    assert!(it.call::<Vec<i16>>("efixed", (vec![1_i16],)).is_err());
    assert!(it.call::<[i16; 2]>("efixed", ([1_i16, 2, 3],)).is_err());
    let error = it.call::<[i64; 3]>("eints", (vec![1_i64],)).unwrap_err();
    assert_eq!(error.to_string(), "expected 3 items, found 1");
}

#[test]
fn maps() {
    let it = echo();
    let map: HashMap<String, i64> = (0..500).map(|i| (format!("key {i}"), i)).collect();
    assert_eq!(
        it.call::<HashMap<String, i64>>("emap", (&map,)).unwrap(),
        map
    );
    let sorted: BTreeMap<String, i64> = map.clone().into_iter().collect();
    assert_eq!(
        it.call::<BTreeMap<String, i64>>("emap", (&sorted,))
            .unwrap(),
        sorted
    );
    let by_number: BTreeMap<i64, Vec<String>> = [(-1, vec!["x".to_owned()]), (7, vec![])].into();
    assert_eq!(
        it.call::<BTreeMap<i64, Vec<String>>>("eintmap", (&by_number,))
            .unwrap(),
        by_number
    );
    assert!(
        it.call::<HashMap<String, i64>>("emap", (HashMap::<String, i64>::new(),))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn tuples_are_structs() {
    let it = echo();
    let result: (i64, String) = it.call("epair", (1, "one")).unwrap();
    assert_eq!(result, (1, "one".to_owned()));
    let point: (i32, u8) = it
        .call("epair", (2, "x"))
        .map(|(a, _): (i32, String)| (a, 3))
        .unwrap();
    assert_eq!(point, (2, 3));
    assert!(it.call::<(i64,)>("epair", (1, "one")).is_err());
    assert!(it.call::<(i64, i64)>("epair", (1, "one")).is_err());
}

/// A structure of the program, mapped by field names.
#[derive(Debug, PartialEq)]
struct Point {
    x: i64,
    y: i64,
}

impl FromUmka for Point {
    fn accepts(ty: TypeRef<'_>) -> bool {
        ty.kind() == Kind::Struct && ty.fields().count() == 2
    }

    fn from_umka(value: ValueRef<'_>) -> Result<Self> {
        Ok(Point {
            x: value.field("x")?.get()?,
            y: value.field("y")?.get()?,
        })
    }
}

impl ToUmka for Point {
    fn accepts(ty: TypeRef<'_>) -> bool {
        <Point as FromUmka>::accepts(ty)
    }

    fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()> {
        target.field("x")?.set(&self.x)?;
        target.field("y")?.set(&self.y)
    }
}

#[test]
fn types_of_the_host() {
    let it = echo();
    let shape = it.function("eshape").unwrap();
    let value = Value::Struct(vec![
        ("name".into(), Value::Str("triangle".into())),
        (
            "points".into(),
            Value::Array(vec![Value::Struct(vec![
                ("x".into(), Value::Int(1)),
                ("y".into(), Value::Int(2)),
            ])]),
        ),
        ("weight".into(), Value::Real(2.5)),
        (
            "tags".into(),
            Value::Map(vec![(Value::Str("a".into()), Value::Int(-1))]),
        ),
        (
            "fixed".into(),
            Value::Array(vec![
                Value::Char(b'a'),
                Value::Char(b'b'),
                Value::Char(b'c'),
            ]),
        ),
        ("extra".into(), Value::Str("more".into())),
        ("color".into(), Value::UInt(2)),
    ]);
    assert_eq!(shape.call::<Value>(vec![value.clone()]).unwrap(), value);

    let program = "type Point = struct { x, y: int }\nfn f*(p: []Point): []Point { p[0].x += p[0].y; return p }";
    let it = Interpreter::new("main.um", program).unwrap();
    let points: Vec<Point> = it.call("f", (vec![Point { x: 1, y: 2 }],)).unwrap();
    assert_eq!(points, [Point { x: 3, y: 2 }]);
}

#[test]
fn pointers() {
    let it = echo();
    assert_eq!(
        it.call::<Option<i64>>("eptr", (Some(5_i64),)).unwrap(),
        Some(5)
    );
    assert_eq!(
        it.call::<Option<i64>>("eptr", (None::<i64>,)).unwrap(),
        None
    );
    assert_eq!(
        it.call::<Value>("eptr", (Value::Int(6),)).unwrap(),
        Value::Int(6)
    );
    assert_eq!(
        it.call::<Value>("eptr", (Value::Null,)).unwrap(),
        Value::Null
    );
    let error = it.call::<Value>("vptr", ()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "what a value of type ^void refers to cannot be read"
    );
}

#[test]
fn anything() {
    let it = echo();
    macro_rules! kind {
        ($value:expr) => {
            it.call::<String>("typeof", ($value,)).unwrap()
        };
    }
    let kinds = [
        kind!(1_i8),
        kind!(1_i16),
        kind!(1_i32),
        kind!(1_i64),
        kind!(1_isize),
        kind!(1_u8),
        kind!(1_u16),
        kind!(1_u32),
        kind!(1_u64),
        kind!(1_usize),
        kind!(true),
        kind!(Char(b'c')),
        kind!(1.0_f32),
        kind!(1.0_f64),
        kind!("s"),
        kind!(Some("s")),
        kind!(Value::Int(1)),
        kind!(Value::UInt(1)),
        kind!(Value::Bool(true)),
        kind!(Value::Char(1)),
        kind!(Value::Real(1.0)),
        kind!(Value::Str(String::new())),
    ];
    assert_snapshot!(kinds.join(" "));
    assert_eq!(
        it.call::<Value>("eany", (Value::Null,)).unwrap(),
        Value::Null
    );
    assert_eq!(
        it.call::<Option<String>>("eany", (None::<String>,))
            .unwrap(),
        None
    );
    assert_eq!(
        it.call::<Option<bool>>("eany", (true,)).unwrap(),
        Some(true)
    );
    let error = it.call::<Option<bool>>("eany", (1,)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conversion);
}

#[test]
fn functions() {
    let it = echo();
    let one = it.function("one").unwrap();
    let back: Function = it.call("efn", (&one,)).unwrap();
    assert_eq!(back.call::<i64>(()).unwrap(), 1);
    let back: Option<Function> = it.call("efn", (Some(one.clone()),)).unwrap();
    assert_eq!(back.unwrap().call::<i64>(()).unwrap(), 1);
    assert!(
        it.call::<Option<Function>>("efn", (None::<Function>,))
            .unwrap()
            .is_none()
    );
    assert_eq!(
        it.call::<Value>("efn", (Value::Null,)).unwrap(),
        Value::Null
    );
    let value: Value = it.call("efn", (Value::Function(one.clone()),)).unwrap();
    assert_eq!(value, Value::Function(back_to(&it, &one)));
    let error = it.call::<Function>("efn", (None::<Function>,)).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the function value is null; read it as Option"
    );
    let error = it
        .call::<Function>("efn", (it.function("nothing").unwrap(),))
        .unwrap_err();
    assert_snapshot!(error.to_string());
}

fn back_to(it: &Interpreter, f: &Function) -> Function {
    it.call("efn", (f,)).unwrap()
}

#[test]
fn enums_and_empty_structs() {
    let it = echo();
    assert_eq!(it.call::<u8>("ecolor", (2_u8,)).unwrap(), 2);
    assert_eq!(
        it.call::<Value>("eempty", (Value::Struct(vec![]),))
            .unwrap(),
        Value::Struct(vec![])
    );
}

#[test]
fn what_does_not_fit_is_refused_before_anything_runs() {
    let it = echo();
    let errors = [
        it.call::<i64>("eint", ()).unwrap_err(),
        it.call::<i64>("eint", (1, 2)).unwrap_err(),
        it.call::<i64>("eint", ("one",)).unwrap_err(),
        it.call::<String>("eint", (1,)).unwrap_err(),
        it.call::<()>("eint", (1,)).unwrap_err(),
        it.call::<i64>("nothing", ()).unwrap_err(),
        it.call::<bool>("eint", (1,)).unwrap_err(),
        it.call::<Char>("eint", (1,)).unwrap_err(),
        it.call::<f32>("ereal", (1.0,)).unwrap_err(),
        it.call::<CString>("eint", (1,)).unwrap_err(),
        it.call::<Vec<i64>>("eint", (1,)).unwrap_err(),
        it.call::<[i64; 1]>("eint", (1,)).unwrap_err(),
        it.call::<HashMap<i64, i64>>("eint", (1,)).unwrap_err(),
        it.call::<BTreeMap<i64, i64>>("eint", (1,)).unwrap_err(),
        it.call::<Option<i64>>("eint", (1,)).unwrap_err(),
        it.call::<Function>("eint", (1,)).unwrap_err(),
        it.call::<(i64,)>("eint", (1,)).unwrap_err(),
        it.call::<i64>("eint", (vec![Value::Array(vec![])],))
            .unwrap_err(),
        it.call::<i64>("eint", (true,)).unwrap_err(),
        it.call::<i64>("eint", (Char(1),)).unwrap_err(),
        it.call::<i64>("eint", (1.0,)).unwrap_err(),
        it.call::<i64>("eint", (1.0_f32,)).unwrap_err(),
        it.call::<i64>("eint", (vec![1],)).unwrap_err(),
        it.call::<i64>("eint", ([1],)).unwrap_err(),
        it.call::<i64>("eint", (HashMap::<i64, i64>::new(),))
            .unwrap_err(),
        it.call::<i64>("eint", (BTreeMap::<i64, i64>::new(),))
            .unwrap_err(),
        it.call::<i64>("eint", (Some(1),)).unwrap_err(),
        it.call::<i64>("eint", ((1,),)).unwrap_err(),
        it.call::<i64>("eint", ((),)).unwrap_err(),
        it.call::<i64>("eint", (it.function("one").unwrap(),))
            .unwrap_err(),
        it.call::<(i64, String)>("epair", ((1,), "")).unwrap_err(),
    ];
    assert!(errors.iter().all(|e| e.kind() == ErrorKind::Conversion));
    assert!(!it.is_terminated());
    let text: Vec<String> = errors.iter().map(ToString::to_string).collect();
    assert_snapshot!(text.join("\n"));
}

#[test]
fn values_that_do_not_fit() {
    let it = echo();
    let call =
        |name: &str, value: Value| it.call::<Value>(name, vec![value]).unwrap_err().to_string();
    let point = |x: &str, y: &str| {
        Value::Struct(vec![(x.into(), Value::Int(1)), (y.into(), Value::Int(1))])
    };
    let text = [
        call("eint", Value::Null),
        call("eint", Value::Str("x".into())),
        call("estr", Value::Int(1)),
        call("eint", Value::Bool(true)),
        call("eint", Value::Char(1)),
        call("eint", Value::Real(1.0)),
        call("eint", Value::Map(vec![])),
        call("eint", Value::Struct(vec![])),
        call("eint", point("x", "y")),
        call("eints", Value::Array(vec![Value::Str("x".into())])),
        call("eany", Value::Array(vec![])),
        call("eshape", point("x", "y")),
        call("eempty", point("x", "y")),
        call("eint", Value::Function(it.function("one").unwrap())),
        call("eints", Value::Int(1)),
    ];
    assert_snapshot!(text.join("\n"));

    let program = "type P = struct { x, y: int }\nfn f*(p: P) {}";
    let it = Interpreter::new("main.um", program).unwrap();
    let error = it.call::<()>("f", vec![point("x", "z")]).unwrap_err();
    assert_eq!(
        error.to_string(),
        "argument 1 of f: no value for the field `y`"
    );
}

#[test]
fn values_that_refer_to_themselves_or_unfold_too_far() {
    let it = Interpreter::new(
        "main.um",
        r"
type Node = struct { next: ^Node }
fn cycle*(): ^Node { n := new(Node); n.next = n; return n }
fn chain*(n: int): ^Node { var head: ^Node; for i := 0; i < n; i++ { x := new(Node); x.next = head; head = x }; return head }
fn shared*(): [][][][]int {
    a := make([]int, 100)
    b := make([][]int, 100)
    for i := 0; i < 100; i++ { b[i] = a }
    c := make([][][]int, 100)
    for i := 0; i < 100; i++ { c[i] = b }
    d := make([][][][]int, 100)
    for i := 0; i < 100; i++ { d[i] = c }
    return d
}
",
    )
    .unwrap();
    let too_deep = it.call::<Value>("cycle", ()).unwrap_err();
    assert_eq!(too_deep.kind(), ErrorKind::Conversion);
    assert!(too_deep.message().contains("too deeply"), "{too_deep}");
    it.call::<Value>("chain", (50,)).unwrap();
    assert!(it.call::<Value>("chain", (100,)).is_err());
    // Four million parts: too much for an emulator that is dozens of times as
    // slow, which sees the same code on the two values above.
    if std::env::var_os("RUMKA_SLOW_TESTS").is_none() {
        let too_large = it.call::<Value>("shared", ()).unwrap_err();
        assert!(
            too_large.message().contains("too many parts"),
            "{too_large}"
        );
    }
    assert!(!it.is_terminated());
}

#[test]
fn a_value_too_deep_to_write() {
    let it = echo();
    let mut value = Value::Int(1);
    for _ in 0..200 {
        value = Value::Array(vec![value]);
    }
    assert!(it.call::<Value>("enested", vec![value]).is_err());
    let program = "type Node = struct { next: ^Node }\nfn f*(n: ^Node) {}";
    let it = Interpreter::new("main.um", program).unwrap();
    let mut node = Value::Null;
    for _ in 0..200 {
        node = Value::Struct(vec![("next".into(), node)]);
    }
    let error = it.call::<()>("f", vec![node]).unwrap_err();
    assert!(error.message().contains("too deeply"), "{error}");
}

#[test]
#[allow(clippy::items_after_statements)] // Each type stands by its use.
fn types_are_described() {
    let seen: Rc<RefCell<Vec<String>>> = Rc::default();
    let out = Rc::clone(&seen);

    struct Look(Vec<String>);
    impl FromUmka for Look {
        fn accepts(_: TypeRef<'_>) -> bool {
            true
        }

        fn from_umka(value: ValueRef<'_>) -> Result<Self> {
            let ty = value.ty();
            let mut lines = vec![format!(
                "{ty} {:?} {ty:?} size={} integer={} enum={} any={} len={:?} element={:?} key={:?} value={:?}",
                ty.kind(),
                ty.size(),
                ty.is_integer(),
                ty.is_enum(),
                ty.is_any(),
                ty.array_len(),
                ty.element(),
                ty.map_key(),
                ty.map_value(),
            )];
            for field in ty.fields() {
                lines.push(format!("  {} {} at {}", field.name, field.ty, field.offset));
            }
            Ok(Look(lines))
        }
    }

    let it = Interpreter::builder()
        .register("look", move |v: Look| out.borrow_mut().extend(v.0))
        .compile(
            "main.um",
            "type Color = enum { red; green }\ntype S = struct { a: int8; b: [2]^str; c: map[int]bool; d: Color; e: any; f: fn (x: int) }\nfn look(v: S)\nfn main() { var s: S; look(s) }",
        )
        .unwrap();
    it.run().unwrap();
    assert_snapshot!(seen.borrow().join("\n"));
}

#[test]
#[allow(clippy::items_after_statements)] // Each type stands by its use.
fn a_conversion_of_the_host_cannot_call_into_the_program() {
    let kept: Rc<RefCell<Option<Function>>> = Rc::default();

    struct Sneaky(Rc<RefCell<Option<Function>>>, Rc<RefCell<String>>);
    impl ToUmka for Sneaky {
        fn accepts(ty: TypeRef<'_>) -> bool {
            ty.kind() == Kind::Int
        }

        fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()> {
            let f = self.0.borrow().clone().unwrap();
            *self.1.borrow_mut() = f.call::<i64>((1,)).unwrap_err().to_string();
            target.set(&1)
        }
    }

    let it = echo();
    *kept.borrow_mut() = Some(it.function("eint").unwrap());
    let message: Rc<RefCell<String>> = Rc::default();
    let result: i64 = it
        .call("eint", (Sneaky(Rc::clone(&kept), Rc::clone(&message)),))
        .unwrap();
    assert_eq!(result, 1);
    assert_eq!(
        *message.borrow(),
        "cannot call into the interpreter from a hook or while a value is converted"
    );
}

#[test]
fn a_value_mut_checks_what_is_written_into_it() {
    // `set` refuses by type, and a conversion used directly still cannot write
    // bytes of the wrong shape.
    struct Wrong;
    impl ToUmka for Wrong {
        fn accepts(_: TypeRef<'_>) -> bool {
            true
        }

        fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()> {
            let ty = target.ty();
            let mut errors = vec![
                1_i64.to_umka(target).err(),
                true.to_umka(target).err(),
                Char(1).to_umka(target).err(),
                1.0_f64.to_umka(target).err(),
                vec![1_i64].to_umka(target).err(),
                HashMap::<i64, i64>::new().to_umka(target).err(),
                (1_i64,).to_umka(target).err(),
                Some(1_i64).to_umka(target).err(),
                target.field("nothing").map(|_| ()).err(),
                target.item(99).map(|_| ()).err(),
                target.set(&1_i64).err(),
            ];
            errors.retain(Option::is_some);
            assert_eq!(errors.len(), 11, "{ty}: {errors:?}");
            "done".to_umka(target)
        }
    }
    let it = echo();
    assert_eq!(it.call::<String>("estr", (Wrong,)).unwrap(), "done");
}

#[test]
fn items_of_a_value_mut() {
    struct Pair;
    impl ToUmka for Pair {
        fn accepts(ty: TypeRef<'_>) -> bool {
            ty.array_len() == Some(3)
        }

        fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()> {
            target.item(2)?.set(&7_i16)?;
            assert!(target.item(3).is_err());
            Ok(())
        }
    }
    let it = echo();
    assert_eq!(it.call::<[i16; 3]>("efixed", (Pair,)).unwrap(), [0, 0, 7]);
}

#[test]
fn reading_a_value_of_the_wrong_shape_is_an_error() {
    struct Probe(Vec<String>);
    impl FromUmka for Probe {
        fn accepts(_: TypeRef<'_>) -> bool {
            true
        }

        fn from_umka(value: ValueRef<'_>) -> Result<Self> {
            let errors = [
                bool::from_umka(value).err(),
                Char::from_umka(value).err(),
                f64::from_umka(value).err(),
                value.bytes().err(),
                value.len().err(),
                value.is_empty().err(),
                value.items().err(),
                value.fields().err(),
                value.field("x").err(),
                value.entries().err(),
                value.deref().err(),
                value.function().err(),
                value.get::<String>().err(),
            ];
            Ok(Probe(
                errors.iter().flatten().map(ToString::to_string).collect(),
            ))
        }
    }
    let it = echo();
    let probe: Probe = it.call("eint", (1,)).unwrap();
    assert_snapshot!(probe.0.join("\n"));
}

/// A [`Value::Map`] is a list of entries: of two with one key, the last is kept,
/// also when it is a null.
#[test]
fn the_last_entry_of_a_key_wins() {
    let interpreter = Interpreter::new(
        "main.um",
        "fn f*(m: map[str]^int): str { return sprintf(\"%v %v\", len(m), m[\"a\"] != null) }",
    )
    .unwrap();
    let key = || Value::Str("a".into());
    let set = |first: Value, last: Value| {
        let map = Value::Map(vec![(key(), first), (key(), last)]);
        interpreter.call::<String>("f", vec![map]).unwrap()
    };
    assert_eq!(set(Value::Int(1), Value::Null), "1 false");
    assert_eq!(set(Value::Null, Value::Int(1)), "1 true");
}
