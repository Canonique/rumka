// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! Values in the memory of an interpreter, and the dynamic [`Value`].

use core::ffi::{CStr, c_char, c_void};
use std::cell::Cell;
use std::ffi::CString;

use rumka_sys as ffi;

use crate::convert::{FromUmka, ToUmka};
use crate::error::{Error, Result};
use crate::function::Function;
use crate::slot::{self, Scalar};
use crate::types::{Kind, TypeRef};

/// How deeply a value may nest when it is converted.
const MAX_DEPTH: u32 = 128;
/// How many parts one conversion may visit. A program can share one array from
/// many places, so the tree a value unfolds to can be far larger than the
/// memory it takes.
const MAX_PARTS: usize = 1 << 22;

/// The limits of one conversion.
pub(crate) struct Budget(Cell<usize>);

impl Budget {
    pub(crate) fn new() -> Self {
        Budget(Cell::new(MAX_PARTS))
    }

    fn take(&self) -> Result<()> {
        let left = self
            .0
            .get()
            .checked_sub(1)
            .ok_or_else(|| Error::conversion("the value has too many parts to convert"))?;
        self.0.set(left);
        Ok(())
    }
}

fn deeper(depth: u32) -> Result<u32> {
    if depth >= MAX_DEPTH {
        return Err(Error::conversion(
            "the value nests too deeply to convert, or refers to itself",
        ));
    }
    Ok(depth + 1)
}

/// A value of type `ty` was read as `wanted`.
fn mismatch(ty: TypeRef<'_>, wanted: &str) -> Error {
    Error::conversion(format!("expected {wanted}, found a value of type {ty}"))
}

/// Something of the host was written where the program has a `ty`.
fn unwritable(ty: TypeRef<'_>, what: &str) -> Error {
    Error::conversion(format!("cannot write {what} as {ty}"))
}

/// A value in the interpreter, seen while it is converted to a Rust type.
///
/// It cannot be kept: [`FromUmka`] copies what it needs out of it.
///
/// ```compile_fail
/// use rumka::{FromUmka, Result, TypeRef, ValueRef};
///
/// struct Borrowed(ValueRef<'static>);
///
/// impl FromUmka for Borrowed {
///     fn accepts(_: TypeRef<'_>) -> bool { true }
///     fn from_umka(value: ValueRef<'_>) -> Result<Self> { Ok(Borrowed(value)) }
/// }
/// ```
#[derive(Clone, Copy)]
pub struct ValueRef<'a> {
    // Invariant: `at` is valid for reads of a value of `ty` in its memory form
    // for the lifetime 'a, during which no Umka code runs.
    ty: TypeRef<'a>,
    at: *const u8,
    budget: &'a Budget,
    depth: u32,
}

impl<'a> ValueRef<'a> {
    /// # Safety
    ///
    /// `at` is valid for reads of a value of `ty` in memory form for 'a, and no
    /// Umka code runs during 'a.
    pub(crate) unsafe fn new(ty: TypeRef<'a>, at: *const u8, budget: &'a Budget) -> Self {
        ValueRef {
            ty,
            at,
            budget,
            depth: 0,
        }
    }

    /// The type of the value.
    #[must_use]
    pub fn ty(self) -> TypeRef<'a> {
        self.ty
    }

    /// The value as `T`.
    ///
    /// # Errors
    ///
    /// When `T` does not take this type, or the value does not fit in `T`.
    pub fn get<T: FromUmka>(self) -> Result<T> {
        if !T::accepts(self.ty) {
            return Err(mismatch(self.ty, core::any::type_name::<T>()));
        }
        T::from_umka(self)
    }

    /// # Safety
    ///
    /// `at` is valid for reads of a value of `ty` for 'a.
    unsafe fn child(self, ty: TypeRef<'a>, at: *const u8) -> Result<ValueRef<'a>> {
        self.budget.take()?;
        Ok(ValueRef {
            ty,
            at,
            budget: self.budget,
            depth: deeper(self.depth)?,
        })
    }

    pub(crate) fn integer(self) -> Result<i128> {
        if !self.ty.is_integer() {
            return Err(mismatch(self.ty, "an integer"));
        }
        let scalar = self
            .ty
            .scalar()
            .ok_or_else(|| mismatch(self.ty, "an integer"))?;
        // SAFETY: the invariant: the memory holds an integer of this width.
        unsafe { slot::read_int(self.at, scalar) }.ok_or_else(|| mismatch(self.ty, "an integer"))
    }

    fn byte(self, kind: Kind, wanted: &str) -> Result<u8> {
        if self.ty.kind() != kind {
            return Err(mismatch(self.ty, wanted));
        }
        // SAFETY: `bool` and `char` are one byte.
        Ok(unsafe { self.at.read() })
    }

    pub(crate) fn boolean(self) -> Result<bool> {
        Ok(self.byte(Kind::Bool, "a bool")? != 0)
    }

    pub(crate) fn character(self) -> Result<u8> {
        self.byte(Kind::Char, "a char")
    }

    pub(crate) fn real(self) -> Result<f64> {
        let scalar = match self.ty.kind() {
            Kind::Real32 => Scalar::F32,
            Kind::Real => Scalar::F64,
            _ => return Err(mismatch(self.ty, "a real")),
        };
        // SAFETY: the memory holds a real of this width.
        unsafe { slot::read_real(self.at, scalar) }.ok_or_else(|| mismatch(self.ty, "a real"))
    }

    /// The bytes of a `str`, without the NUL that ends it.
    ///
    /// # Errors
    ///
    /// When the value is not a `str`.
    pub fn bytes(self) -> Result<&'a [u8]> {
        if self.ty.kind() != Kind::Str {
            return Err(mismatch(self.ty, "a str"));
        }
        // SAFETY: the memory of a `str` is one pointer.
        let text = unsafe { slot::read_ptr(self.at) };
        if text.is_null() {
            return Ok(&[]);
        }
        // SAFETY: a non-null `str` is a NUL-terminated string of the
        // interpreter, not collected while no Umka code runs.
        Ok(unsafe { CStr::from_ptr(text.cast::<c_char>()) }.to_bytes())
    }

    /// The number of items of an array, of entries of a map or of fields of a
    /// structure.
    ///
    /// # Errors
    ///
    /// When the value is none of these.
    pub fn len(self) -> Result<usize> {
        let len = match self.ty.kind() {
            Kind::Array | Kind::Struct => self.ty.len(),
            // SAFETY: the memory is a dynamic array.
            Kind::DynArray => {
                // SAFETY: the memory is a dynamic array.
                usize::try_from(unsafe { ffi::rumka_dynarray_len(self.at.cast::<c_void>()) })
                    .unwrap_or(0)
            }
            // SAFETY: the memory is a map.
            Kind::Map => usize::try_from(unsafe { ffi::rumka_map_len(self.at.cast::<c_void>()) })
                .unwrap_or(0),
            _ => return Err(mismatch(self.ty, "an array, a map or a struct")),
        };
        Ok(len)
    }

    /// Whether [`len`](Self::len) is zero.
    ///
    /// # Errors
    ///
    /// As [`len`](Self::len).
    pub fn is_empty(self) -> Result<bool> {
        Ok(self.len()? == 0)
    }

    /// The items of a `[N]T` or a `[]T`.
    ///
    /// # Errors
    ///
    /// When the value is not an array, or has too many parts.
    pub fn items(self) -> Result<Vec<ValueRef<'a>>> {
        let element = match self.ty.kind() {
            Kind::Array | Kind::DynArray => self.ty.element(),
            _ => None,
        };
        let element = element.ok_or_else(|| mismatch(self.ty, "an array"))?;
        let len = self.len()?;
        let data = if self.ty.kind() == Kind::Array || len == 0 {
            self.at
        } else {
            // SAFETY: the memory is a dynamic array.
            unsafe { ffi::rumka_dynarray_data(self.at.cast::<c_void>()) }
                .cast::<u8>()
                .cast_const()
        };
        let size = element.size();
        (0..len)
            .map(|index| {
                // SAFETY: the array holds `len` items of `size` bytes from `data`.
                unsafe { self.child(element, data.add(index * size)) }
            })
            .collect()
    }

    /// The fields of a structure, with their names.
    ///
    /// # Errors
    ///
    /// When the value is not a structure, or has too many parts.
    pub fn fields(self) -> Result<Vec<(&'a str, ValueRef<'a>)>> {
        if self.ty.kind() != Kind::Struct {
            return Err(mismatch(self.ty, "a struct"));
        }
        self.ty
            .fields()
            .map(|field| {
                // SAFETY: a field lies within the structure at its offset.
                let value = unsafe { self.child(field.ty, self.at.add(field.offset)) }?;
                Ok((field.name, value))
            })
            .collect()
    }

    /// One field of a structure.
    ///
    /// # Errors
    ///
    /// When the value is not a structure or has no such field.
    pub fn field(self, name: &str) -> Result<ValueRef<'a>> {
        self.fields()?
            .into_iter()
            .find(|(field, _)| *field == name)
            .map(|(_, value)| value)
            .ok_or_else(|| Error::conversion(format!("{} has no field `{name}`", self.ty)))
    }

    /// The entries of a map, in the order of its keys.
    ///
    /// # Errors
    ///
    /// When the value is not a map, or has too many parts.
    pub fn entries(self) -> Result<Vec<(ValueRef<'a>, ValueRef<'a>)>> {
        let (Some(key_type), Some(value_type)) = (self.ty.map_key(), self.ty.map_value()) else {
            return Err(mismatch(self.ty, "a map"));
        };
        let len = self.len()?;
        if len > MAX_PARTS {
            return Err(Error::conversion("the map is too large to convert"));
        }
        let mut keys = vec![core::ptr::null_mut::<c_void>(); len];
        let mut values = vec![core::ptr::null_mut::<c_void>(); len];
        let capacity = i32::try_from(len).unwrap_or(0);
        // SAFETY: the memory is a map, and both arrays hold `capacity` entries.
        let count = unsafe {
            ffi::rumka_map_entries(
                self.at.cast::<c_void>(),
                keys.as_mut_ptr(),
                values.as_mut_ptr(),
                capacity,
            )
        };
        keys.into_iter()
            .zip(values)
            .take(usize::try_from(count).unwrap_or(0))
            .map(|(key, value)| {
                // SAFETY: the map keeps each key and value in memory of its own
                // type.
                unsafe {
                    Ok((
                        self.child(key_type, key.cast::<u8>())?,
                        self.child(value_type, value.cast::<u8>())?,
                    ))
                }
            })
            .collect()
    }

    /// What a `^T` points to, or the value an `any` or another interface holds.
    /// `None` for `null` and for an empty interface.
    ///
    /// # Errors
    ///
    /// For other types, and for a pointer whose target cannot be read
    /// (`^void`).
    pub fn deref(self) -> Result<Option<ValueRef<'a>>> {
        let (target, ty) = match self.ty.kind() {
            Kind::Pointer => {
                // SAFETY: the memory of a pointer is one pointer.
                let target = unsafe { slot::read_ptr(self.at) };
                (target, self.ty.element())
            }
            Kind::Interface => {
                let mut target: *mut c_void = core::ptr::null_mut();
                let mut pointer: *const ffi::UmkaType = core::ptr::null();
                // SAFETY: the memory is an interface and both out pointers are
                // valid.
                unsafe {
                    ffi::rumka_any_get(self.at.cast::<c_void>(), &raw mut target, &raw mut pointer);
                }
                // SAFETY: the type word of an interface is null or a type of
                // this program.
                let pointer = unsafe { TypeRef::new(pointer, self.ty.inner) };
                if pointer.is_none() {
                    return Ok(None);
                }
                (target.cast::<u8>(), pointer.and_then(TypeRef::element))
            }
            _ => return Err(mismatch(self.ty, "a pointer or an interface")),
        };
        if target.is_null() {
            return Ok(None);
        }
        match ty {
            Some(ty) if !matches!(ty.kind(), Kind::Void | Kind::Other) => {
                // SAFETY: a pointer of Umka's refers to a live value of its
                // target type.
                unsafe { self.child(ty, target) }.map(Some)
            }
            _ => Err(Error::conversion(format!(
                "what a value of type {} refers to cannot be read",
                self.ty
            ))),
        }
    }

    /// A function value. `None` when the closure is null.
    ///
    /// # Errors
    ///
    /// When the value is not a closure.
    pub fn function(self) -> Result<Option<Function>> {
        let ty = self
            .ty
            .closure_function()
            .ok_or_else(|| mismatch(self.ty, "a function"))?;
        let mut entry = 0_i64;
        let mut upvalue: *mut c_void = core::ptr::null_mut();
        let mut upvalue_type: *const ffi::UmkaType = core::ptr::null();
        // SAFETY: the memory is a closure and the out pointers are valid.
        unsafe {
            ffi::rumka_closure_get(
                self.at.cast::<c_void>(),
                &raw mut entry,
                &raw mut upvalue,
                &raw mut upvalue_type,
            );
        }
        if entry <= 0 {
            return Ok(None);
        }
        // SAFETY: the parts were just read from a closure of this type in this
        // interpreter.
        Ok(Some(unsafe {
            Function::new(ty, entry, upvalue, upvalue_type, None)
        }))
    }
}

/// A place in the interpreter that a Rust value is written to.
///
/// A [`ToUmka`] implementation receives one, zeroed, and fills it with
/// [`set`](Self::set), [`field`](Self::field) or [`item`](Self::item).
pub struct ValueMut<'a> {
    // Invariant: `at` is valid for reads and writes of a value of `ty` in its
    // memory form for 'a, holds zeroes or a value of `ty`, and is either
    // scanned by Umka or written before any Umka code runs.
    ty: TypeRef<'a>,
    at: *mut u8,
    budget: &'a Budget,
    depth: u32,
}

impl<'a> ValueMut<'a> {
    /// # Safety
    ///
    /// `at` satisfies the invariant above for 'a.
    pub(crate) unsafe fn new(ty: TypeRef<'a>, at: *mut u8, budget: &'a Budget) -> Self {
        ValueMut {
            ty,
            at,
            budget,
            depth: 0,
        }
    }

    /// The type to write.
    #[must_use]
    pub fn ty(&self) -> TypeRef<'a> {
        self.ty
    }

    /// Writes `value`.
    ///
    /// # Errors
    ///
    /// When `T` cannot be written as this type, or the value does not fit.
    pub fn set<T: ToUmka + ?Sized>(&mut self, value: &T) -> Result<()> {
        if !T::accepts(self.ty) {
            return Err(Error::conversion(format!(
                "cannot write {} as {}",
                core::any::type_name::<T>(),
                self.ty
            )));
        }
        value.to_umka(self)
    }

    /// # Safety
    ///
    /// `at` satisfies the invariant above for a value of `ty`.
    unsafe fn child<'b>(&self, ty: TypeRef<'b>, at: *mut u8) -> Result<ValueMut<'b>>
    where
        'a: 'b,
    {
        self.budget.take()?;
        Ok(ValueMut {
            ty,
            at,
            budget: self.budget,
            depth: deeper(self.depth)?,
        })
    }

    /// One field of a structure.
    ///
    /// # Errors
    ///
    /// When the type is not a structure or has no such field.
    pub fn field(&mut self, name: &str) -> Result<ValueMut<'_>> {
        let field = self
            .ty
            .fields()
            .find(|field| field.name == name)
            .ok_or_else(|| Error::conversion(format!("{} has no field `{name}`", self.ty)))?;
        // SAFETY: a field lies within the structure at its offset.
        unsafe { self.child(field.ty, self.at.add(field.offset)) }
    }

    /// One item of a `[N]T`, or one field of a structure by its position.
    ///
    /// # Errors
    ///
    /// When there is no such item.
    pub fn item(&mut self, index: usize) -> Result<ValueMut<'_>> {
        let (ty, offset) = match self.ty.kind() {
            Kind::Struct => self.ty.field(index).map(|field| (field.ty, field.offset)),
            Kind::Array if index < self.ty.len() => self
                .ty
                .element()
                .map(|element| (element, index * element.size())),
            _ => None,
        }
        .ok_or_else(|| Error::conversion(format!("{} has no item {index}", self.ty)))?;
        // SAFETY: the item lies within the value at its offset.
        unsafe { self.child(ty, self.at.add(offset)) }
    }

    pub(crate) fn write_integer(&mut self, value: i128) -> Result<()> {
        let scalar = self
            .ty
            .scalar()
            .filter(|_| self.ty.is_integer())
            .ok_or_else(|| unwritable(self.ty, "an integer"))?;
        // SAFETY: the memory holds an integer of this width.
        if unsafe { slot::write_int(self.at, scalar, value) } {
            Ok(())
        } else {
            Err(Error::conversion(format!(
                "{value} does not fit in {}",
                self.ty
            )))
        }
    }

    fn write_byte(&mut self, kind: Kind, wanted: &str, value: u8) -> Result<()> {
        if self.ty.kind() != kind {
            return Err(unwritable(self.ty, wanted));
        }
        // SAFETY: `bool` and `char` are one byte.
        unsafe { self.at.write(value) };
        Ok(())
    }

    pub(crate) fn write_boolean(&mut self, value: bool) -> Result<()> {
        self.write_byte(Kind::Bool, "a bool", u8::from(value))
    }

    pub(crate) fn write_character(&mut self, value: u8) -> Result<()> {
        self.write_byte(Kind::Char, "a char", value)
    }

    pub(crate) fn write_real(&mut self, value: f64) -> Result<()> {
        let scalar = match self.ty.kind() {
            Kind::Real32 => Scalar::F32,
            Kind::Real => Scalar::F64,
            _ => return Err(unwritable(self.ty, "a real")),
        };
        // SAFETY: the memory holds a real of this width.
        if unsafe { slot::write_real(self.at, scalar, value) } {
            Ok(())
        } else {
            Err(Error::conversion(format!(
                "{value} cannot be held exactly by real32"
            )))
        }
    }

    pub(crate) fn write_text(&mut self, value: &[u8]) -> Result<()> {
        if self.ty.kind() != Kind::Str {
            return Err(unwritable(self.ty, "a str"));
        }
        check_text_length(value.len())?;
        let text = CString::new(value)
            .map_err(|_| Error::conversion("a str cannot hold a NUL character"))?;
        let inner = self.ty.inner;
        // SAFETY: the string is NUL-terminated; the shim contains Umka errors.
        let stored = unsafe { ffi::rumka_make_str(inner.umka(), text.as_ptr()) };
        if stored.is_null() {
            return Err(inner.fatal());
        }
        // SAFETY: the memory of a `str` is one pointer.
        unsafe { slot::write_ptr(self.at, stored.cast::<u8>()) };
        Ok(())
    }

    /// Makes a `[]T` of `len` zeroed items, or checks the length of a `[N]T`,
    /// and hands out each item in turn.
    pub(crate) fn write_items(
        &mut self,
        len: usize,
        mut write: impl FnMut(usize, &mut ValueMut<'a>) -> Result<()>,
    ) -> Result<()> {
        let element = match self.ty.kind() {
            Kind::Array | Kind::DynArray => self.ty.element(),
            _ => None,
        };
        let element = element.ok_or_else(|| unwritable(self.ty, "an array"))?;
        let data = if self.ty.kind() == Kind::Array {
            if len != self.ty.len() {
                return Err(Error::conversion(format!(
                    "{} takes {} items, not {len}",
                    self.ty,
                    self.ty.len()
                )));
            }
            self.at
        } else {
            let count = i32::try_from(len)
                .ok()
                .filter(|_| len <= MAX_PARTS && len.saturating_mul(element.size()) <= 1 << 30)
                .ok_or_else(|| Error::conversion("the array is too long"))?;
            let inner = self.ty.inner;
            // SAFETY: the memory is a zeroed dynamic array of this type, and the
            // size of the items fits in an `int`; the shim contains Umka errors.
            let made = unsafe {
                ffi::rumka_make_dynarray(inner.umka(), self.at.cast(), self.ty.raw(), count)
            };
            if !made {
                return Err(inner.fatal());
            }
            // SAFETY: the memory is now a dynamic array.
            unsafe { ffi::rumka_dynarray_data(self.at.cast()) }.cast::<u8>()
        };
        let size = element.size();
        for index in 0..len {
            // SAFETY: there are `len` zeroed items of `size` bytes from `data`.
            let mut item = unsafe { self.child(element, data.add(index * size)) }?;
            write(index, &mut item)?;
        }
        Ok(())
    }

    /// Fills a map. `write_key` and `write_value` get each entry of `entries`.
    pub(crate) fn write_map<K, V>(
        &mut self,
        entries: impl Iterator<Item = (K, V)>,
        mut write_key: impl FnMut(K, &mut ValueMut<'_>) -> Result<()>,
        mut write_value: impl FnMut(V, &mut ValueMut<'_>) -> Result<()>,
    ) -> Result<()> {
        let (Some(key_type), Some(value_type)) = (self.ty.map_key(), self.ty.map_value()) else {
            return Err(unwritable(self.ty, "a map"));
        };
        let inner = self.ty.inner;
        // SAFETY: the memory is a zeroed map of this type.
        if !unsafe { ffi::rumka_map_init(inner.umka(), self.at.cast(), self.ty.raw()) } {
            return Err(inner.fatal());
        }
        let mut buffer = vec![0_u64; key_type.size().div_ceil(8).max(1)];
        for (key, value) in entries {
            buffer.fill(0);
            let key_at = buffer.as_mut_ptr().cast::<u8>();
            // SAFETY: the buffer is zeroed, aligned and large enough for a key;
            // no Umka code runs before the map copies it.
            let mut slot = unsafe { self.child(key_type, key_at) }?;
            write_key(key, &mut slot)?;
            // SAFETY: the map is initialised and the key is of its key type.
            let item =
                unsafe { ffi::rumka_map_insert(inner.umka(), self.at.cast(), key_at.cast()) };
            if item.is_null() {
                return Err(inner.fatal());
            }
            let item = item.cast::<u8>();
            // A key given twice has a value already, and a null writes nothing:
            // the last entry of a key wins only over zeroed memory.
            // SAFETY: the map returned the memory of the value of this key.
            unsafe { item.write_bytes(0, value_type.size()) };
            // SAFETY: as above, and zeroed.
            let mut item = unsafe { self.child(value_type, item) }?;
            write_value(value, &mut item)?;
        }
        Ok(())
    }

    /// Allocates a value of `ty` in the interpreter's heap, lets `write` fill it,
    /// and returns its address.
    fn allocate(
        &self,
        ty: TypeRef<'a>,
        write: impl FnOnce(&mut ValueMut<'a>) -> Result<()>,
    ) -> Result<*mut u8> {
        let inner = ty.inner;
        // SAFETY: the type is of this interpreter; the shim contains Umka errors.
        let target = unsafe { ffi::rumka_make_value(inner.umka(), ty.raw()) }.cast::<u8>();
        if target.is_null() {
            return Err(inner.fatal());
        }
        // SAFETY: a new zeroed allocation of this type, not collected while no
        // Umka code runs.
        let mut value = unsafe { self.child(ty, target) }?;
        write(&mut value)?;
        Ok(target)
    }

    /// Writes a pointer to a new value that `write` fills.
    pub(crate) fn write_pointer(
        &mut self,
        write: impl FnOnce(&mut ValueMut<'a>) -> Result<()>,
    ) -> Result<()> {
        let element = match self.ty.kind() {
            Kind::Pointer => self.ty.element(),
            _ => None,
        };
        let element = element
            .filter(|element| !matches!(element.kind(), Kind::Void | Kind::Other))
            .ok_or_else(|| unwritable(self.ty, "a pointer"))?;
        let target = self.allocate(element, write)?;
        // SAFETY: the memory of a pointer is one pointer.
        unsafe { slot::write_ptr(self.at, target) };
        Ok(())
    }

    /// Writes an `any` holding a new scalar or `str` of the given kind.
    pub(crate) fn write_boxed(
        &mut self,
        kind: Kind,
        write: impl FnOnce(&mut ValueMut<'a>) -> Result<()>,
    ) -> Result<()> {
        if !self.ty.is_any() {
            return Err(unwritable(self.ty, "an any"));
        }
        let inner = self.ty.inner;
        let (ty, pointer) = inner.boxable(kind)?;
        let target = self.allocate(ty, write)?;
        // SAFETY: the memory is an `any`; the type word is the pointer type to
        // what the data word points to, as Umka lays it out.
        unsafe { ffi::rumka_any_set(self.at.cast(), target.cast(), pointer.raw()) };
        Ok(())
    }

    /// Writes zeroes: `null`, an empty interface, a null closure.
    pub(crate) fn write_null(&mut self) -> Result<()> {
        if !matches!(
            self.ty.kind(),
            Kind::Pointer | Kind::Interface | Kind::Closure
        ) {
            return Err(Error::conversion(format!("{} cannot be null", self.ty)));
        }
        // SAFETY: the memory holds a value of `size` bytes.
        unsafe { self.at.write_bytes(0, self.ty.size()) };
        Ok(())
    }

    pub(crate) fn write_function(&mut self, function: &Function) -> Result<()> {
        let wanted = self
            .ty
            .closure_function()
            .ok_or_else(|| unwritable(self.ty, "a function"))?;
        // SAFETY: the memory is a closure of this type.
        unsafe { function.store(wanted, self.at) }
    }
}

/// The longest text the host hands to Umka. Umka keeps lengths in an `int`, and
/// its string allocation writes out of bounds past it.
pub(crate) const MAX_TEXT: usize = 1 << 30;

/// Refuses a text that Umka cannot hold, before Umka sees it.
pub(crate) fn check_text_length(len: usize) -> Result<()> {
    if len > MAX_TEXT {
        return Err(Error::conversion("the text is longer than 1 GiB"));
    }
    Ok(())
}

/// Any value a program can hand to the host, or the other way round.
///
/// Pointers are followed and `any` is opened, so both convert to what they hold;
/// `null` and an empty `any` are [`Value::Null`].
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub enum Value {
    /// `null`, an empty `any`, a null closure, or no result.
    #[default]
    Null,
    /// A `bool`.
    Bool(bool),
    /// A `char`.
    Char(u8),
    /// A signed integer or an enumeration of one.
    Int(i64),
    /// An unsigned integer or an enumeration of one.
    UInt(u64),
    /// A `real32` or a `real`.
    Real(f64),
    /// A `str` in UTF-8. Read a `str` that is not as
    /// [`CString`](std::ffi::CString).
    Str(String),
    /// A `[N]T` or a `[]T`.
    Array(Vec<Value>),
    /// A map, in the order of its keys.
    Map(Vec<(Value, Value)>),
    /// A structure, its fields in their declared order.
    Struct(Vec<(String, Value)>),
    /// A function value.
    Function(Function),
}

impl FromUmka for Value {
    fn accepts(ty: TypeRef<'_>) -> bool {
        !matches!(ty.kind(), Kind::Fiber | Kind::Other)
    }

    fn from_umka(value: ValueRef<'_>) -> Result<Self> {
        let ty = value.ty();
        Ok(match ty.kind() {
            Kind::Void => Value::Null,
            Kind::Int8 | Kind::Int16 | Kind::Int32 | Kind::Int => {
                Value::Int(narrow(value.integer()?)?)
            }
            Kind::UInt8 | Kind::UInt16 | Kind::UInt32 | Kind::UInt => {
                Value::UInt(narrow(value.integer()?)?)
            }
            Kind::Bool => Value::Bool(value.boolean()?),
            Kind::Char => Value::Char(value.character()?),
            Kind::Real32 | Kind::Real => Value::Real(value.real()?),
            Kind::Str => Value::Str(value.get()?),
            Kind::Array | Kind::DynArray => Value::Array(
                value
                    .items()?
                    .into_iter()
                    .map(Value::from_umka)
                    .collect::<Result<_>>()?,
            ),
            Kind::Map => Value::Map(
                value
                    .entries()?
                    .into_iter()
                    .map(|(key, item)| Ok((Value::from_umka(key)?, Value::from_umka(item)?)))
                    .collect::<Result<_>>()?,
            ),
            Kind::Struct => Value::Struct(
                value
                    .fields()?
                    .into_iter()
                    .map(|(name, field)| Ok((name.to_owned(), Value::from_umka(field)?)))
                    .collect::<Result<_>>()?,
            ),
            Kind::Pointer | Kind::Interface => match value.deref()? {
                Some(target) => Value::from_umka(target)?,
                None => Value::Null,
            },
            Kind::Closure => value.function()?.map_or(Value::Null, Value::Function),
            Kind::Fiber | Kind::Other => return Err(mismatch(ty, "a value the host can read")),
        })
    }
}

fn narrow<T: TryFrom<i128>>(value: i128) -> Result<T> {
    T::try_from(value).map_err(|_| Error::conversion("the integer is out of range"))
}

impl ToUmka for Value {
    fn accepts(ty: TypeRef<'_>) -> bool {
        !matches!(ty.kind(), Kind::Fiber | Kind::Other)
    }

    fn to_umka(&self, target: &mut ValueMut<'_>) -> Result<()> {
        let ty = target.ty();
        if *self == Value::Null {
            return if ty.kind() == Kind::Void {
                Ok(())
            } else {
                target.write_null()
            };
        }
        if ty.is_any() {
            return match self {
                Value::Bool(value) => target.write_boxed(Kind::Bool, |t| t.write_boolean(*value)),
                Value::Char(value) => target.write_boxed(Kind::Char, |t| t.write_character(*value)),
                Value::Int(value) => {
                    target.write_boxed(Kind::Int, |t| t.write_integer((*value).into()))
                }
                Value::UInt(value) => {
                    target.write_boxed(Kind::UInt, |t| t.write_integer((*value).into()))
                }
                Value::Real(value) => target.write_boxed(Kind::Real, |t| t.write_real(*value)),
                Value::Str(value) => {
                    target.write_boxed(Kind::Str, |t| t.write_text(value.as_bytes()))
                }
                _ => Err(Error::conversion(
                    "only a bool, a char, a number or a str can be written into an any",
                )),
            };
        }
        if ty.kind() == Kind::Pointer {
            return target.write_pointer(|t| self.to_umka(t));
        }
        match self {
            Value::Null => Ok(()),
            Value::Bool(value) => target.write_boolean(*value),
            Value::Char(value) => target.write_character(*value),
            Value::Int(value) => target.write_integer((*value).into()),
            Value::UInt(value) => target.write_integer((*value).into()),
            Value::Real(value) => target.write_real(*value),
            Value::Str(value) => target.write_text(value.as_bytes()),
            Value::Array(items) => {
                target.write_items(items.len(), |index, item| items[index].to_umka(item))
            }
            Value::Map(entries) => target.write_map(
                entries.iter().map(|(key, value)| (key, value)),
                Value::to_umka,
                Value::to_umka,
            ),
            Value::Struct(fields) => {
                if ty.kind() != Kind::Struct || fields.len() != ty.len() {
                    return Err(Error::conversion(format!(
                        "a struct of {} fields cannot be written as {ty}",
                        fields.len()
                    )));
                }
                for field in ty.fields() {
                    let (_, value) = fields
                        .iter()
                        .find(|(name, _)| name == field.name)
                        .ok_or_else(|| {
                            Error::conversion(format!("no value for the field `{}`", field.name))
                        })?;
                    value.to_umka(&mut target.field(field.name)?)?;
                }
                Ok(())
            }
            Value::Function(function) => target.write_function(function),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_that_umka_cannot_hold_is_refused() {
        assert!(check_text_length(MAX_TEXT).is_ok());
        let error = check_text_length(MAX_TEXT + 1).expect_err("too long");
        assert_eq!(error.message(), "the text is longer than 1 GiB");
    }
}
