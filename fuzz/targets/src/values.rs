// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! Values through calls into a program and back, directly and by way of host
//! functions.

use std::collections::BTreeMap;

use rumka::{Interpreter, Value};

/// The types the program echoes.
#[derive(Clone, Copy)]
enum Type {
    Int8,
    Int,
    Uint16,
    Uint,
    Bool,
    Char,
    Real32,
    Real,
    Str,
    Ints,
    Strs,
    Fixed,
    Map,
    Point,
    Pointer,
    Any,
    Nested,
}

const TYPES: [(Type, &str); 17] = [
    (Type::Int8, "int8"),
    (Type::Int, "int"),
    (Type::Uint16, "uint16"),
    (Type::Uint, "uint"),
    (Type::Bool, "bool"),
    (Type::Char, "char"),
    (Type::Real32, "real32"),
    (Type::Real, "real"),
    (Type::Str, "str"),
    (Type::Ints, "[]int"),
    (Type::Strs, "[]str"),
    (Type::Fixed, "[3]str"),
    (Type::Map, "map[str]int"),
    (Type::Point, "Point"),
    (Type::Pointer, "^Point"),
    (Type::Any, "any"),
    (Type::Nested, "[][]map[int][]str"),
];

/// Bytes of the input turned into values.
struct Input<'a>(&'a [u8]);

impl Input<'_> {
    fn byte(&mut self) -> u8 {
        let Some((first, rest)) = self.0.split_first() else {
            return 0;
        };
        self.0 = rest;
        *first
    }

    fn word(&mut self) -> u64 {
        match self.byte() % 4 {
            0 => u64::from(self.byte()),
            1 => u64::MAX - u64::from(self.byte()),
            2 => 1 << (self.byte() % 64),
            _ => u64::from_le_bytes(std::array::from_fn(|_| self.byte())),
        }
    }

    fn text(&mut self) -> String {
        let length = usize::from(self.byte() % 24);
        let bytes: Vec<u8> = (0..length).map(|_| self.byte()).collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn list(&mut self, item: impl Fn(&mut Self) -> Value) -> Value {
        let length = usize::from(self.byte() % 8);
        Value::Array((0..length).map(|_| item(self)).collect())
    }

    fn point(&mut self) -> Value {
        Value::Struct(vec![
            ("x".to_owned(), Value::Int(self.word().cast_signed())),
            ("name".to_owned(), Value::Str(self.text())),
        ])
    }

    fn scalar(&mut self) -> Value {
        match self.byte() % 7 {
            0 => Value::Int(self.word().cast_signed()),
            1 => Value::UInt(self.word()),
            2 => Value::Bool(self.byte() & 1 == 1),
            3 => Value::Char(self.byte()),
            4 => Value::Real(f64::from_bits(self.word())),
            5 => Value::Str(self.text()),
            _ => Value::Null,
        }
    }

    /// A value for `ty`, now and then one that does not fit it.
    fn value(&mut self, ty: Type) -> Value {
        if self.byte() == 0xFF {
            return self.scalar();
        }
        match ty {
            Type::Int8 => Value::Int(i64::from(self.byte().cast_signed())),
            Type::Int => Value::Int(self.word().cast_signed()),
            Type::Uint16 => Value::UInt(self.word() % (1 << 17)),
            Type::Uint => Value::UInt(self.word()),
            Type::Bool => Value::Bool(self.byte() & 1 == 1),
            Type::Char => Value::Char(self.byte()),
            Type::Real32 => Value::Real(f64::from(f32::from_bits(self.word() as u32))),
            Type::Real => Value::Real(f64::from_bits(self.word())),
            Type::Str => Value::Str(self.text()),
            Type::Ints => self.list(|i| Value::Int(i.word().cast_signed())),
            Type::Strs => self.list(|i| Value::Str(i.text())),
            Type::Fixed => Value::Array((0..3).map(|_| Value::Str(self.text())).collect()),
            Type::Map => {
                let length = self.byte() % 16;
                Value::Map(
                    (0..length)
                        .map(|_| (Value::Str(self.text()), Value::Int(i64::from(self.byte()))))
                        .collect(),
                )
            }
            Type::Point => self.point(),
            Type::Pointer => {
                if self.byte() & 1 == 1 {
                    self.point()
                } else {
                    Value::Null
                }
            }
            Type::Any => self.scalar(),
            Type::Nested => self.list(|i| {
                i.list(|i| {
                    let length = i.byte() % 4;
                    Value::Map(
                        (0..length)
                            .map(|_| {
                                (
                                    Value::Int(i64::from(i.byte())),
                                    i.list(|i| Value::Str(i.text())),
                                )
                            })
                            .collect(),
                    )
                })
            }),
        }
    }
}

fn program() -> String {
    let mut source = String::from("type Point = struct { x: int; name: str }\n");
    for (index, (_, name)) in TYPES.iter().enumerate() {
        source.push_str(&format!(
            "fn h{index}(v: {name}): {name}\n\
             fn direct{index}*(v: {name}): {name} {{ gc(); return v }}\n\
             fn host{index}*(v: {name}): {name} {{ r := h{index}(v); gc(); return r }}\n"
        ));
    }
    source
}

fn interpreter() -> Interpreter {
    let mut builder = Interpreter::builder();
    for index in 0..TYPES.len() {
        builder = builder.register(format!("h{index}"), |v: Value| v);
    }
    builder
        .compile("main.um", &program())
        .expect("the fixed program compiles")
}

/// The same value however it was built: an integer by its number whether it
/// came as signed or unsigned, maps sorted with the last of equal keys, reals by
/// their bits.
fn canonical(value: &Value) -> String {
    match value {
        Value::Int(int) => format!("int {int}"),
        Value::UInt(int) => format!("int {int}"),
        Value::Real(real) if real.is_nan() => "nan".to_owned(),
        Value::Real(real) => format!("real {:x}", real.to_bits()),
        Value::Array(items) => format!("{:?}", items.iter().map(canonical).collect::<Vec<_>>()),
        Value::Map(entries) => {
            let map: BTreeMap<String, String> = entries
                .iter()
                .map(|(key, item)| (canonical(key), canonical(item)))
                .collect();
            format!("{map:?}")
        }
        Value::Struct(fields) => format!(
            "{:?}",
            fields
                .iter()
                .map(|(name, field)| (name, canonical(field)))
                .collect::<Vec<_>>()
        ),
        other => format!("{other:?}"),
    }
}

thread_local! {
    static INTERPRETER: Interpreter = interpreter();
}

/// Sends values through the program and checks that what comes back is what
/// went in.
pub fn values(data: &[u8]) {
    let mut input = Input(data);
    INTERPRETER.with(|interpreter| {
        for _ in 0..4 {
            let choice = input.byte();
            let index = usize::from(choice / 2) % TYPES.len();
            let way = if choice & 1 == 0 { "direct" } else { "host" };
            let value = input.value(TYPES[index].0);
            // Umka takes an infinity for an overflow when a program stores it, as
            // the `host` functions do, and that ends the program.
            if way == "host"
                && matches!(TYPES[index].0, Type::Real | Type::Real32)
                && matches!(value, Value::Real(real) if real.is_infinite())
            {
                continue;
            }
            let result = interpreter.call::<Value>(&format!("{way}{index}"), vec![value.clone()]);
            match result {
                // A pointer and an any read back as what they hold.
                Ok(result) => assert_eq!(
                    canonical(&result),
                    canonical(&value),
                    "{} {way}",
                    TYPES[index].1
                ),
                // Refused before anything ran: out of range, a NUL, a wrong shape.
                Err(_) => assert!(!interpreter.is_terminated(), "{value:?}"),
            }
        }
        assert_eq!(interpreter.pinned_values(), 0);
    });
}
