// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! Umka's description of its types.

use core::ffi::{CStr, c_char, c_int};
use core::fmt;
use core::ptr::NonNull;

use rumka_sys as ffi;

use crate::interp::Inner;
use crate::slot::Scalar;

/// The sort of an Umka type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Kind {
    /// No value: the result of a function that returns nothing.
    Void,
    /// `int8`, `int16`, `int32`, `int` (64 bits), and the enumerations of them.
    Int8,
    /// See [`Kind::Int8`].
    Int16,
    /// See [`Kind::Int8`].
    Int32,
    /// See [`Kind::Int8`].
    Int,
    /// `uint8`, `uint16`, `uint32`, `uint`, and the enumerations of them.
    UInt8,
    /// See [`Kind::UInt8`].
    UInt16,
    /// See [`Kind::UInt8`].
    UInt32,
    /// See [`Kind::UInt8`].
    UInt,
    /// `bool`.
    Bool,
    /// `char`, one byte.
    Char,
    /// `real32`.
    Real32,
    /// `real`.
    Real,
    /// `^T`.
    Pointer,
    /// `[N]T`.
    Array,
    /// `[]T`.
    DynArray,
    /// `str`.
    Str,
    /// `map[K]V`.
    Map,
    /// `struct`, also what a function with several results returns.
    Struct,
    /// `any` and the other interfaces.
    Interface,
    /// `fn (...)`, a function value.
    Closure,
    /// `fiber`.
    Fiber,
    /// Anything a host never meets in a value.
    Other,
}

/// A type of the compiled program. It lives as long as the interpreter.
#[derive(Clone, Copy)]
pub struct TypeRef<'a> {
    raw: NonNull<ffi::UmkaType>,
    pub(crate) inner: &'a Inner,
}

impl<'a> TypeRef<'a> {
    /// `None` for a null pointer.
    ///
    /// # Safety
    ///
    /// `raw` is null or a type of the compiler of `inner`.
    pub(crate) unsafe fn new(raw: *const ffi::UmkaType, inner: &'a Inner) -> Option<Self> {
        NonNull::new(raw.cast_mut()).map(|raw| TypeRef { raw, inner })
    }

    pub(crate) fn raw(self) -> *const ffi::UmkaType {
        self.raw.as_ptr()
    }

    /// A type this one refers to.
    fn related(self, raw: *const ffi::UmkaType) -> Option<Self> {
        // SAFETY: every caller passes a type it got from this type, so from the
        // same compiler, or null.
        unsafe { TypeRef::new(raw, self.inner) }
    }

    /// The sort of the type.
    #[must_use]
    pub fn kind(self) -> Kind {
        // SAFETY: the type lives as long as `inner`, which is borrowed.
        match unsafe { ffi::rumka_type_kind(self.raw()) } {
            ffi::RUMKA_KIND_VOID => Kind::Void,
            ffi::RUMKA_KIND_INT8 => Kind::Int8,
            ffi::RUMKA_KIND_INT16 => Kind::Int16,
            ffi::RUMKA_KIND_INT32 => Kind::Int32,
            ffi::RUMKA_KIND_INT => Kind::Int,
            ffi::RUMKA_KIND_UINT8 => Kind::UInt8,
            ffi::RUMKA_KIND_UINT16 => Kind::UInt16,
            ffi::RUMKA_KIND_UINT32 => Kind::UInt32,
            ffi::RUMKA_KIND_UINT => Kind::UInt,
            ffi::RUMKA_KIND_BOOL => Kind::Bool,
            ffi::RUMKA_KIND_CHAR => Kind::Char,
            ffi::RUMKA_KIND_REAL32 => Kind::Real32,
            ffi::RUMKA_KIND_REAL => Kind::Real,
            ffi::RUMKA_KIND_PTR => Kind::Pointer,
            ffi::RUMKA_KIND_ARRAY => Kind::Array,
            ffi::RUMKA_KIND_DYNARRAY => Kind::DynArray,
            ffi::RUMKA_KIND_STR => Kind::Str,
            ffi::RUMKA_KIND_MAP => Kind::Map,
            ffi::RUMKA_KIND_STRUCT => Kind::Struct,
            ffi::RUMKA_KIND_INTERFACE => Kind::Interface,
            ffi::RUMKA_KIND_CLOSURE => Kind::Closure,
            ffi::RUMKA_KIND_FIBER => Kind::Fiber,
            _ => Kind::Other,
        }
    }

    pub(crate) fn scalar(self) -> Option<Scalar> {
        Some(match self.kind() {
            Kind::Int8 => Scalar::I8,
            Kind::Int16 => Scalar::I16,
            Kind::Int32 => Scalar::I32,
            Kind::Int => Scalar::I64,
            Kind::UInt8 | Kind::Bool | Kind::Char => Scalar::U8,
            Kind::UInt16 => Scalar::U16,
            Kind::UInt32 => Scalar::U32,
            Kind::UInt => Scalar::U64,
            Kind::Real32 => Scalar::F32,
            Kind::Real => Scalar::F64,
            Kind::Pointer | Kind::Str => Scalar::Word,
            _ => return None,
        })
    }

    /// Whether this is an integer type, enumerations included.
    #[must_use]
    pub fn is_integer(self) -> bool {
        matches!(
            self.kind(),
            Kind::Int8
                | Kind::Int16
                | Kind::Int32
                | Kind::Int
                | Kind::UInt8
                | Kind::UInt16
                | Kind::UInt32
                | Kind::UInt
        )
    }

    /// Whether this is an enumeration.
    #[must_use]
    pub fn is_enum(self) -> bool {
        // SAFETY: as in `kind`.
        unsafe { ffi::rumka_type_is_enum(self.raw()) }
    }

    /// Whether this is `any`, the interface without methods.
    #[must_use]
    pub fn is_any(self) -> bool {
        self.kind() == Kind::Interface && self.len() == 2
    }

    /// What a pointer points to, or the items of an array.
    #[must_use]
    pub fn element(self) -> Option<Self> {
        // SAFETY: as in `kind`.
        self.related(unsafe { ffi::rumka_type_base(self.raw()) })
    }

    /// The length of a `[N]T`, the number of fields of a structure.
    #[must_use]
    pub(crate) fn len(self) -> usize {
        // SAFETY: as in `kind`.
        usize::try_from(unsafe { ffi::rumka_type_len(self.raw()) }).unwrap_or(0)
    }

    /// The length of a `[N]T`.
    #[must_use]
    pub fn array_len(self) -> Option<usize> {
        (self.kind() == Kind::Array).then(|| self.len())
    }

    /// The size of a value in memory, in bytes.
    #[must_use]
    pub fn size(self) -> usize {
        // SAFETY: as in `kind`.
        usize::try_from(unsafe { ffi::rumka_type_size(self.raw()) }).unwrap_or(0)
    }

    /// The fields of a structure; none for other types.
    pub fn fields(self) -> impl Iterator<Item = Field<'a>> {
        let count = if self.kind() == Kind::Struct {
            self.len()
        } else {
            0
        };
        (0..count).filter_map(move |index| self.field(index))
    }

    pub(crate) fn field(self, index: usize) -> Option<Field<'a>> {
        let index = c_int::try_from(index).ok()?;
        let mut name: *const c_char = core::ptr::null();
        let mut ty: *const ffi::UmkaType = core::ptr::null();
        let mut offset: c_int = 0;
        // SAFETY: the out pointers are valid; the shim checks the index.
        let found = unsafe {
            ffi::rumka_type_field(
                self.raw(),
                index,
                &raw mut name,
                &raw mut ty,
                &raw mut offset,
            )
        };
        if !found {
            return None;
        }
        Some(Field {
            // SAFETY: a field name is a NUL-terminated string of the compiler,
            // alive as long as the type.
            name: unsafe { CStr::from_ptr(name) }.to_str().unwrap_or("?"),
            ty: self.related(ty)?,
            offset: usize::try_from(offset).ok()?,
        })
    }

    /// The key type of a map.
    #[must_use]
    pub fn map_key(self) -> Option<Self> {
        // SAFETY: the shim takes only map types here, as checked first.
        (self.kind() == Kind::Map)
            .then(|| self.related(unsafe { ffi::rumka_type_map_key(self.raw()) }))
            .flatten()
    }

    /// The value type of a map.
    #[must_use]
    pub fn map_value(self) -> Option<Self> {
        // SAFETY: as in `map_key`.
        (self.kind() == Kind::Map)
            .then(|| self.related(unsafe { ffi::rumka_type_map_item(self.raw()) }))
            .flatten()
    }

    /// The function type behind a closure type.
    pub(crate) fn closure_function(self) -> Option<Self> {
        // SAFETY: as in `kind`; the shim returns null for other types.
        self.related(unsafe { ffi::rumka_type_closure_fn(self.raw()) })
    }

    /// The parameter types of a function type.
    pub(crate) fn parameters(self) -> Vec<Self> {
        // SAFETY: only called on function types.
        let count = unsafe { ffi::rumka_sig_params(self.raw()) };
        (0..count)
            // SAFETY: the shim checks the index.
            .filter_map(|index| self.related(unsafe { ffi::rumka_sig_param(self.raw(), index) }))
            .collect()
    }

    /// The result type of a function type.
    pub(crate) fn result(self) -> Option<Self> {
        // SAFETY: only called on function types.
        self.related(unsafe { ffi::rumka_sig_result(self.raw()) })
    }

    pub(crate) fn equivalent(self, other: TypeRef<'_>) -> bool {
        // SAFETY: both types live as long as their borrowed interpreters.
        unsafe { ffi::rumka_type_equivalent(self.raw(), other.raw()) }
    }

    /// The type as the program would write it.
    #[must_use]
    pub fn name(self) -> String {
        let mut buffer = [0 as c_char; ffi::RUMKA_NAME_SIZE as usize];
        // SAFETY: the buffer has the size the shim writes at most.
        unsafe {
            ffi::rumka_type_spelling(self.inner.umka(), self.raw(), buffer.as_mut_ptr());
        }
        // SAFETY: the shim wrote a NUL-terminated string into the zeroed buffer.
        let name = unsafe { CStr::from_ptr(buffer.as_ptr()) };
        name.to_string_lossy().into_owned()
    }
}

impl fmt::Debug for TypeRef<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("TypeRef").field(&self.name()).finish()
    }
}

impl fmt::Display for TypeRef<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name())
    }
}

/// A field of a structure type.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Field<'a> {
    /// The field's name.
    pub name: &'a str,
    /// Its type.
    pub ty: TypeRef<'a>,
    /// Its place in the structure, in bytes.
    pub offset: usize,
}
