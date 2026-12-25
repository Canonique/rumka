// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! Converting between Rust and Umka values.

use std::collections::{BTreeMap, HashMap};
use std::ffi::{CStr, CString};
use std::hash::{BuildHasher, Hash};

use crate::error::{Error, Result};
use crate::function::Function;
use crate::types::{Kind, TypeRef};
use crate::value::{Value, ValueMut, ValueRef};

/// A Rust type that can be read from an Umka value.
///
/// | Rust | Umka |
/// |---|---|
/// | `bool`, [`Char`] | `bool`, `char` |
/// | `i8` to `u64`, `isize`, `usize` | any integer type or enumeration, range checked |
/// | `f64`, `f32` | `real` and `real32`; `real32` |
/// | `String`, [`CString`] | `str` |
/// | `Vec<T>`, `[T; N]` | `[]T`, `[N]T` |
/// | `HashMap<K, V>`, `BTreeMap<K, V>` | `map[K]V` |
/// | a tuple | a `struct` with as many fields, as several results are |
/// | `Option<T>` | `^T`, `any`, a `fn` value |
/// | [`Function`] | a `fn` value |
/// | [`Value`] | anything but a `fiber` |
/// | `()` | no result |
///
/// Implement it for a type of your own to read an Umka `struct` by its field
/// names with [`ValueRef::field`].
pub trait FromUmka: Sized {
    /// Whether values of `ty` can be read as `Self`. The signature of a host
    /// function and the result of a typed call are checked with this before any
    /// program code runs.
    fn accepts(ty: TypeRef<'_>) -> bool;

    /// Reads the value.
    ///
    /// # Errors
    ///
    /// When the value does not fit, such as an integer out of range.
    fn from_umka(value: ValueRef<'_>) -> Result<Self>;
}

/// A Rust type that can be written as an Umka value.
///
/// The types of [`FromUmka`] can be written too, as can `&T`, `str`, `[T]` and
/// [`CStr`]. A `bool`, a number or a string written into an `any` keeps the
/// Umka type that matches its Rust type.
pub trait ToUmka {
    /// Whether `Self` can be written as `ty`.
    fn accepts(ty: TypeRef<'_>) -> bool;

    /// Writes the value into `target`.
    ///
    /// # Errors
    ///
    /// When the value does not fit the type of `target`.
    fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()>;
}

/// The arguments of a call into Umka: a tuple of [`ToUmka`] values, or
/// [`Value`]s.
pub trait IntoArgs {
    /// How many there are.
    fn arity(&self) -> usize;

    /// Writes the argument at `index`.
    ///
    /// # Errors
    ///
    /// When it does not fit the parameter.
    fn write_arg(&self, index: usize, target: &mut ValueMut<'_>) -> Result<()>;
}

/// An Umka `char`: one byte.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Char(pub u8);

fn out_of_range<T>(value: i128) -> Error {
    Error::conversion(format!(
        "{value} is out of range for {}",
        core::any::type_name::<T>()
    ))
}

impl FromUmka for () {
    fn accepts(ty: TypeRef<'_>) -> bool {
        ty.kind() == Kind::Void
    }

    fn from_umka(_: ValueRef<'_>) -> Result<Self> {
        Ok(())
    }
}

impl ToUmka for () {
    fn accepts(ty: TypeRef<'_>) -> bool {
        ty.kind() == Kind::Void
    }

    fn to_umka(&self, _: &mut ValueMut<'_>) -> Result<()> {
        Ok(())
    }
}

impl FromUmka for bool {
    fn accepts(ty: TypeRef<'_>) -> bool {
        ty.kind() == Kind::Bool
    }

    fn from_umka(value: ValueRef<'_>) -> Result<Self> {
        value.boolean()
    }
}

impl ToUmka for bool {
    fn accepts(ty: TypeRef<'_>) -> bool {
        ty.kind() == Kind::Bool || ty.is_any()
    }

    fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()> {
        if target.ty().is_any() {
            target.write_boxed(Kind::Bool, |t| t.write_boolean(*self))
        } else {
            target.write_boolean(*self)
        }
    }
}

impl FromUmka for Char {
    fn accepts(ty: TypeRef<'_>) -> bool {
        ty.kind() == Kind::Char
    }

    fn from_umka(value: ValueRef<'_>) -> Result<Self> {
        value.character().map(Char)
    }
}

impl ToUmka for Char {
    fn accepts(ty: TypeRef<'_>) -> bool {
        ty.kind() == Kind::Char || ty.is_any()
    }

    fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()> {
        if target.ty().is_any() {
            target.write_boxed(Kind::Char, |t| t.write_character(self.0))
        } else {
            target.write_character(self.0)
        }
    }
}

macro_rules! integers {
    ($($ty:ty => $kind:ident),*) => {$(
        impl FromUmka for $ty {
            fn accepts(ty: TypeRef<'_>) -> bool {
                ty.is_integer()
            }

            fn from_umka(value: ValueRef<'_>) -> Result<Self> {
                let wide = value.integer()?;
                <$ty>::try_from(wide).map_err(|_| out_of_range::<$ty>(wide))
            }
        }

        impl ToUmka for $ty {
            fn accepts(ty: TypeRef<'_>) -> bool {
                ty.is_integer() || ty.is_any()
            }

            fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()> {
                // Lossless: no integer type here is wider than 64 bits.
                // `isize` and `usize` have no `From` into `i128`.
                #[allow(clippy::cast_lossless)]
                let wide = *self as i128;
                if target.ty().is_any() {
                    target.write_boxed(Kind::$kind, |t| t.write_integer(wide))
                } else {
                    target.write_integer(wide)
                }
            }
        }
    )*};
}

integers!(
    i8 => Int8, i16 => Int16, i32 => Int32, i64 => Int, isize => Int,
    u8 => UInt8, u16 => UInt16, u32 => UInt32, u64 => UInt, usize => UInt
);

impl FromUmka for f64 {
    fn accepts(ty: TypeRef<'_>) -> bool {
        matches!(ty.kind(), Kind::Real | Kind::Real32)
    }

    fn from_umka(value: ValueRef<'_>) -> Result<Self> {
        value.real()
    }
}

impl ToUmka for f64 {
    fn accepts(ty: TypeRef<'_>) -> bool {
        matches!(ty.kind(), Kind::Real | Kind::Real32) || ty.is_any()
    }

    fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()> {
        if target.ty().is_any() {
            target.write_boxed(Kind::Real, |t| t.write_real(*self))
        } else {
            target.write_real(*self)
        }
    }
}

impl FromUmka for f32 {
    fn accepts(ty: TypeRef<'_>) -> bool {
        ty.kind() == Kind::Real32
    }

    #[allow(clippy::cast_possible_truncation)]
    fn from_umka(value: ValueRef<'_>) -> Result<Self> {
        // A real32 widened to f64 comes back exactly.
        value.real().map(|wide| wide as f32)
    }
}

impl ToUmka for f32 {
    fn accepts(ty: TypeRef<'_>) -> bool {
        matches!(ty.kind(), Kind::Real | Kind::Real32) || ty.is_any()
    }

    fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()> {
        if target.ty().is_any() {
            target.write_boxed(Kind::Real32, |t| t.write_real((*self).into()))
        } else {
            target.write_real((*self).into())
        }
    }
}

fn takes_text(ty: TypeRef<'_>) -> bool {
    ty.kind() == Kind::Str || ty.is_any()
}

fn put_text(bytes: &[u8], target: &mut ValueMut<'_>) -> Result<()> {
    if target.ty().is_any() {
        target.write_boxed(Kind::Str, |t| t.write_text(bytes))
    } else {
        target.write_text(bytes)
    }
}

impl FromUmka for String {
    fn accepts(ty: TypeRef<'_>) -> bool {
        ty.kind() == Kind::Str
    }

    fn from_umka(value: ValueRef<'_>) -> Result<Self> {
        String::from_utf8(value.bytes()?.to_vec())
            .map_err(|_| Error::conversion("the str is not valid UTF-8; read it as CString"))
    }
}

impl FromUmka for CString {
    fn accepts(ty: TypeRef<'_>) -> bool {
        ty.kind() == Kind::Str
    }

    fn from_umka(value: ValueRef<'_>) -> Result<Self> {
        CString::new(value.bytes()?).map_err(|_| Error::conversion("the str holds a NUL"))
    }
}

macro_rules! texts {
    ($($ty:ty => $bytes:ident),*) => {$(
        impl ToUmka for $ty {
            fn accepts(ty: TypeRef<'_>) -> bool {
                takes_text(ty)
            }

            fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()> {
                put_text(self.$bytes(), target)
            }
        }
    )*};
}

texts!(str => as_bytes, String => as_bytes, CStr => to_bytes, CString => to_bytes);

impl<T: ToUmka + ?Sized> ToUmka for &T {
    fn accepts(ty: TypeRef<'_>) -> bool {
        T::accepts(ty)
    }

    fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()> {
        (**self).to_umka(target)
    }
}

fn item_of(ty: TypeRef<'_>) -> Option<TypeRef<'_>> {
    matches!(ty.kind(), Kind::Array | Kind::DynArray)
        .then(|| ty.element())
        .flatten()
}

impl<T: FromUmka> FromUmka for Vec<T> {
    fn accepts(ty: TypeRef<'_>) -> bool {
        item_of(ty).is_some_and(T::accepts)
    }

    fn from_umka(value: ValueRef<'_>) -> Result<Self> {
        value.items()?.into_iter().map(T::from_umka).collect()
    }
}

impl<T: ToUmka> ToUmka for [T] {
    fn accepts(ty: TypeRef<'_>) -> bool {
        item_of(ty).is_some_and(T::accepts)
    }

    fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()> {
        target.write_items(self.len(), |index, item| item.set(&self[index]))
    }
}

impl<T: ToUmka> ToUmka for Vec<T> {
    fn accepts(ty: TypeRef<'_>) -> bool {
        <[T]>::accepts(ty)
    }

    fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()> {
        self.as_slice().to_umka(target)
    }
}

impl<T: FromUmka, const N: usize> FromUmka for [T; N] {
    fn accepts(ty: TypeRef<'_>) -> bool {
        ty.array_len().is_none_or(|len| len == N) && item_of(ty).is_some_and(T::accepts)
    }

    fn from_umka(value: ValueRef<'_>) -> Result<Self> {
        let items = Vec::<T>::from_umka(value)?;
        let len = items.len();
        items
            .try_into()
            .map_err(|_| Error::conversion(format!("expected {N} items, found {len}")))
    }
}

impl<T: ToUmka, const N: usize> ToUmka for [T; N] {
    fn accepts(ty: TypeRef<'_>) -> bool {
        ty.array_len().is_none_or(|len| len == N) && item_of(ty).is_some_and(T::accepts)
    }

    fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()> {
        self.as_slice().to_umka(target)
    }
}

fn takes_map(
    ty: TypeRef<'_>,
    key: fn(TypeRef<'_>) -> bool,
    value: fn(TypeRef<'_>) -> bool,
) -> bool {
    ty.map_key().is_some_and(key) && ty.map_value().is_some_and(value)
}

fn read_map<K: FromUmka, V: FromUmka, M: FromIterator<(K, V)>>(value: ValueRef<'_>) -> Result<M> {
    value
        .entries()?
        .into_iter()
        .map(|(key, item)| Ok((K::from_umka(key)?, V::from_umka(item)?)))
        .collect()
}

impl<K, V, S> FromUmka for HashMap<K, V, S>
where
    K: FromUmka + Eq + Hash,
    V: FromUmka,
    S: BuildHasher + Default,
{
    fn accepts(ty: TypeRef<'_>) -> bool {
        takes_map(ty, K::accepts, V::accepts)
    }

    fn from_umka(value: ValueRef<'_>) -> Result<Self> {
        read_map(value)
    }
}

impl<K: ToUmka, V: ToUmka, S> ToUmka for HashMap<K, V, S> {
    fn accepts(ty: TypeRef<'_>) -> bool {
        takes_map(ty, K::accepts, V::accepts)
    }

    fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()> {
        target.write_map(self.iter(), |key, t| t.set(key), |item, t| t.set(item))
    }
}

impl<K: FromUmka + Ord, V: FromUmka> FromUmka for BTreeMap<K, V> {
    fn accepts(ty: TypeRef<'_>) -> bool {
        takes_map(ty, K::accepts, V::accepts)
    }

    fn from_umka(value: ValueRef<'_>) -> Result<Self> {
        read_map(value)
    }
}

impl<K: ToUmka, V: ToUmka> ToUmka for BTreeMap<K, V> {
    fn accepts(ty: TypeRef<'_>) -> bool {
        takes_map(ty, K::accepts, V::accepts)
    }

    fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()> {
        target.write_map(self.iter(), |key, t| t.set(key), |item, t| t.set(item))
    }
}

impl<T: FromUmka> FromUmka for Option<T> {
    fn accepts(ty: TypeRef<'_>) -> bool {
        match ty.kind() {
            Kind::Pointer => ty.element().is_some_and(T::accepts),
            // What the value holds is only known when it is read.
            Kind::Interface => true,
            Kind::Closure => T::accepts(ty),
            _ => false,
        }
    }

    fn from_umka(value: ValueRef<'_>) -> Result<Self> {
        if value.ty().kind() == Kind::Closure {
            return match value.function()? {
                Some(_) => T::from_umka(value).map(Some),
                None => Ok(None),
            };
        }
        value.deref()?.map(ValueRef::get).transpose()
    }
}

impl<T: ToUmka> ToUmka for Option<T> {
    fn accepts(ty: TypeRef<'_>) -> bool {
        match ty.kind() {
            Kind::Pointer => ty.element().is_some_and(T::accepts),
            Kind::Interface => ty.is_any() && T::accepts(ty),
            Kind::Closure => T::accepts(ty),
            _ => false,
        }
    }

    fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()> {
        match (self, target.ty().kind()) {
            (None, _) => target.write_null(),
            (Some(value), Kind::Pointer) => target.write_pointer(|t| t.set(value)),
            (Some(value), _) => target.set(value),
        }
    }
}

impl FromUmka for Function {
    fn accepts(ty: TypeRef<'_>) -> bool {
        ty.kind() == Kind::Closure
    }

    fn from_umka(value: ValueRef<'_>) -> Result<Self> {
        value
            .function()?
            .ok_or_else(|| Error::conversion("the function value is null; read it as Option"))
    }
}

impl ToUmka for Function {
    fn accepts(ty: TypeRef<'_>) -> bool {
        ty.kind() == Kind::Closure
    }

    fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()> {
        target.write_function(self)
    }
}

fn count(ty: TypeRef<'_>, len: usize) -> bool {
    ty.kind() == Kind::Struct && ty.len() == len
}

macro_rules! tuples {
    ($len:literal: $($name:ident $index:tt),+) => {
        impl<$($name: FromUmka),+> FromUmka for ($($name,)+) {
            fn accepts(ty: TypeRef<'_>) -> bool {
                count(ty, $len)
                    && $(ty.field($index).is_some_and(|field| $name::accepts(field.ty)))&&+
            }

            fn from_umka(value: ValueRef<'_>) -> Result<Self> {
                let fields = value.fields()?;
                if fields.len() != $len {
                    return Err(Error::conversion(format!(
                        "expected a struct of {} fields, found {}",
                        $len,
                        value.ty()
                    )));
                }
                Ok(($(fields[$index].1.get::<$name>()?,)+))
            }
        }

        impl<$($name: ToUmka),+> ToUmka for ($($name,)+) {
            fn accepts(ty: TypeRef<'_>) -> bool {
                count(ty, $len)
                    && $(ty.field($index).is_some_and(|field| $name::accepts(field.ty)))&&+
            }

            fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()> {
                if !count(target.ty(), $len) {
                    return Err(Error::conversion(format!(
                        "a tuple of {} values cannot be written as {}",
                        $len,
                        target.ty()
                    )));
                }
                $(target.item($index)?.set(&self.$index)?;)+
                Ok(())
            }
        }

        impl<$($name: ToUmka),+> IntoArgs for ($($name,)+) {
            fn arity(&self) -> usize {
                $len
            }

            fn write_arg(&self, index: usize, target: &mut ValueMut<'_>) -> Result<()> {
                match index {
                    $($index => target.set(&self.$index),)+
                    _ => Err(Error::conversion("there is no such argument")),
                }
            }
        }
    };
}

tuples!(1: A 0);
tuples!(2: A 0, B 1);
tuples!(3: A 0, B 1, C 2);
tuples!(4: A 0, B 1, C 2, D 3);
tuples!(5: A 0, B 1, C 2, D 3, E 4);
tuples!(6: A 0, B 1, C 2, D 3, E 4, F 5);
tuples!(7: A 0, B 1, C 2, D 3, E 4, F 5, G 6);
tuples!(8: A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7);
tuples!(9: A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8);
tuples!(10: A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9);
tuples!(11: A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10);
tuples!(12: A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11);

impl IntoArgs for () {
    fn arity(&self) -> usize {
        0
    }

    fn write_arg(&self, _: usize, _: &mut ValueMut<'_>) -> Result<()> {
        Err(Error::conversion("there is no such argument"))
    }
}

impl IntoArgs for &[Value] {
    fn arity(&self) -> usize {
        self.len()
    }

    fn write_arg(&self, index: usize, target: &mut ValueMut<'_>) -> Result<()> {
        self.get(index)
            .ok_or_else(|| Error::conversion("there is no such argument"))?
            .to_umka(target)
    }
}

impl IntoArgs for Vec<Value> {
    fn arity(&self) -> usize {
        self.len()
    }

    fn write_arg(&self, index: usize, target: &mut ValueMut<'_>) -> Result<()> {
        self.as_slice().write_arg(index, target)
    }
}
