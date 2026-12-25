// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! Reading and writing Umka values in memory. Nothing here calls into C, so miri
//! checks it on memory the tests provide.
//!
//! Umka keeps a value in one of two forms. In *memory* (globals, structure
//! fields, array items, parameters) it has the layout of its type: an `int8` is
//! one byte, a `real32` is an `f32`. In a *result slot* every scalar fills eight
//! bytes: integers widened to 64 bits, both real types as `f64`.

use core::ptr;

/// The size of an Umka stack slot.
pub(crate) const SLOT: usize = 8;

/// How the bytes of a scalar are to be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scalar {
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    /// Everything that is copied as it is: pointers and strings.
    Word,
}

impl Scalar {
    /// The least and greatest value of an integer scalar, `None` for one that
    /// is not an integer.
    pub(crate) const fn range(self) -> Option<(i128, i128)> {
        Some(match self {
            Scalar::I8 => (i8::MIN as i128, i8::MAX as i128),
            Scalar::I16 => (i16::MIN as i128, i16::MAX as i128),
            Scalar::I32 => (i32::MIN as i128, i32::MAX as i128),
            Scalar::I64 => (i64::MIN as i128, i64::MAX as i128),
            Scalar::U8 => (0, u8::MAX as i128),
            Scalar::U16 => (0, u16::MAX as i128),
            Scalar::U32 => (0, u32::MAX as i128),
            Scalar::U64 => (0, u64::MAX as i128),
            Scalar::F32 | Scalar::F64 | Scalar::Word => return None,
        })
    }
}

/// Reads an integer of the given width. `None` for a scalar that is not one.
///
/// # Safety
///
/// `at` is valid for reads of the width of `scalar`.
pub(crate) unsafe fn read_int(at: *const u8, scalar: Scalar) -> Option<i128> {
    // SAFETY: the caller guarantees the width of `scalar` is readable;
    // `read_unaligned` asks for no alignment.
    unsafe {
        Some(match scalar {
            Scalar::I8 => i128::from(at.cast::<i8>().read_unaligned()),
            Scalar::I16 => i128::from(at.cast::<i16>().read_unaligned()),
            Scalar::I32 => i128::from(at.cast::<i32>().read_unaligned()),
            Scalar::I64 => i128::from(at.cast::<i64>().read_unaligned()),
            Scalar::U8 => i128::from(at.read()),
            Scalar::U16 => i128::from(at.cast::<u16>().read_unaligned()),
            Scalar::U32 => i128::from(at.cast::<u32>().read_unaligned()),
            Scalar::U64 => i128::from(at.cast::<u64>().read_unaligned()),
            Scalar::F32 | Scalar::F64 | Scalar::Word => return None,
        })
    }
}

/// Writes an integer of the given width. `false`, and nothing written, when the
/// value does not fit or the scalar is not an integer.
///
/// # Safety
///
/// `at` is valid for writes of the width of `scalar`.
pub(crate) unsafe fn write_int(at: *mut u8, scalar: Scalar, value: i128) -> bool {
    if !scalar
        .range()
        .is_some_and(|(min, max)| (min..=max).contains(&value))
    {
        return false;
    }
    // SAFETY: the caller guarantees the width of `scalar` is writable, and the
    // range check above makes each conversion lossless.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    unsafe {
        match scalar {
            Scalar::I8 | Scalar::U8 => at.write(value as u8),
            Scalar::I16 | Scalar::U16 => at.cast::<u16>().write_unaligned(value as u16),
            Scalar::I32 | Scalar::U32 => at.cast::<u32>().write_unaligned(value as u32),
            _ => at.cast::<u64>().write_unaligned(value as u64),
        }
    }
    true
}

/// Reads a `real32` or a `real`.
///
/// # Safety
///
/// `at` is valid for reads of the width of `scalar`.
pub(crate) unsafe fn read_real(at: *const u8, scalar: Scalar) -> Option<f64> {
    // SAFETY: the caller guarantees the width of `scalar` is readable.
    unsafe {
        match scalar {
            Scalar::F32 => Some(f64::from(at.cast::<f32>().read_unaligned())),
            Scalar::F64 => Some(at.cast::<f64>().read_unaligned()),
            _ => None,
        }
    }
}

/// Writes a `real32` or a `real`. `false`, and nothing written, when a `real32`
/// cannot hold the value exactly.
///
/// # Safety
///
/// `at` is valid for writes of the width of `scalar`.
pub(crate) unsafe fn write_real(at: *mut u8, scalar: Scalar, value: f64) -> bool {
    match scalar {
        Scalar::F32 => {
            #[allow(clippy::cast_possible_truncation)]
            let narrow = value as f32;
            if f64::from(narrow).to_bits() != value.to_bits() && !value.is_nan() {
                return false;
            }
            // SAFETY: the caller guarantees four bytes are writable.
            unsafe { at.cast::<f32>().write_unaligned(narrow) };
        }
        // SAFETY: the caller guarantees eight bytes are writable.
        Scalar::F64 => unsafe { at.cast::<f64>().write_unaligned(value) },
        _ => return false,
    }
    true
}

/// Reads a pointer (a `str`, a `^T`, the data of an array).
///
/// # Safety
///
/// `at` is valid for reads of a pointer.
pub(crate) unsafe fn read_ptr(at: *const u8) -> *mut u8 {
    // SAFETY: the caller guarantees a pointer is readable; reading it as a
    // pointer keeps its provenance.
    unsafe { at.cast::<*mut u8>().read_unaligned() }
}

/// Writes a pointer.
///
/// # Safety
///
/// `at` is valid for writes of a pointer.
pub(crate) unsafe fn write_ptr(at: *mut u8, value: *const u8) {
    // SAFETY: the caller guarantees a pointer is writable.
    unsafe { at.cast::<*const u8>().write_unaligned(value) };
}

/// Turns a result slot, as the VM leaves it, into the memory form of `scalar`.
///
/// # Safety
///
/// `slot` is valid for reads of [`SLOT`] bytes and `memory` for writes of
/// [`SLOT`] bytes; they do not overlap.
pub(crate) unsafe fn narrow(slot: *const u8, scalar: Scalar, memory: *mut u8) {
    // SAFETY: both pointers are good for a whole slot.
    unsafe {
        match scalar {
            Scalar::F32 => {
                #[allow(clippy::cast_possible_truncation)]
                let value = slot.cast::<f64>().read_unaligned() as f32;
                memory.cast::<f32>().write_unaligned(value);
            }
            Scalar::F64 | Scalar::Word => ptr::copy_nonoverlapping(slot, memory, SLOT),
            _ => {
                let value = slot.cast::<u64>().read_unaligned();
                #[allow(clippy::cast_possible_truncation)]
                match scalar {
                    Scalar::I8 | Scalar::U8 => memory.write(value as u8),
                    Scalar::I16 | Scalar::U16 => memory.cast::<u16>().write_unaligned(value as u16),
                    Scalar::I32 | Scalar::U32 => memory.cast::<u32>().write_unaligned(value as u32),
                    _ => memory.cast::<u64>().write_unaligned(value),
                }
            }
        }
    }
}

/// Turns the memory form of `scalar` into a result slot, as the VM expects it.
///
/// # Safety
///
/// `memory` is valid for reads of [`SLOT`] bytes and `slot` for writes of
/// [`SLOT`] bytes; they do not overlap.
pub(crate) unsafe fn widen(memory: *const u8, scalar: Scalar, slot: *mut u8) {
    // SAFETY: both pointers are good for a whole slot.
    unsafe {
        if scalar == Scalar::F32 {
            let value = f64::from(memory.cast::<f32>().read_unaligned());
            slot.cast::<f64>().write_unaligned(value);
        } else if let Some(value) = read_int(memory, scalar) {
            // The two's complement bits of a value that fits in 64 of them.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            slot.cast::<u64>().write_unaligned(value as u64);
        } else {
            ptr::copy_nonoverlapping(memory, slot, SLOT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INTEGERS: [Scalar; 8] = [
        Scalar::I8,
        Scalar::I16,
        Scalar::I32,
        Scalar::I64,
        Scalar::U8,
        Scalar::U16,
        Scalar::U32,
        Scalar::U64,
    ];

    #[test]
    fn integers_keep_their_value_and_refuse_what_does_not_fit() {
        for scalar in INTEGERS {
            let (min, max) = scalar.range().expect("an integer");
            for value in [min, max, 0, 1] {
                let mut memory = [0_u64; 1];
                let at = memory.as_mut_ptr().cast::<u8>();
                // SAFETY: `memory` holds eight bytes, the widest scalar.
                unsafe {
                    assert!(write_int(at, scalar, value));
                    assert_eq!(read_int(at, scalar), Some(value));
                }
            }
            let mut memory = [0_u64; 1];
            let at = memory.as_mut_ptr().cast::<u8>();
            // SAFETY: as above.
            unsafe {
                assert!(!write_int(at, scalar, min - 1));
                assert!(!write_int(at, scalar, max + 1));
            }
            assert_eq!(memory, [0]);
        }
    }

    #[test]
    fn integers_do_not_touch_their_neighbours() {
        let mut memory = [0xAA_u8; 16];
        let at = memory.as_mut_ptr();
        // SAFETY: two bytes at offset 3 are within the sixteen.
        unsafe { assert!(write_int(at.add(3), Scalar::I16, -2)) };
        assert_eq!(memory[2], 0xAA);
        assert_eq!(memory[5], 0xAA);
    }

    #[test]
    fn non_integers_are_not_read_or_written_as_integers() {
        let mut memory = [0_u64; 1];
        let at = memory.as_mut_ptr().cast::<u8>();
        for scalar in [Scalar::F32, Scalar::F64, Scalar::Word] {
            // SAFETY: `memory` holds eight bytes.
            unsafe {
                assert_eq!(read_int(at, scalar), None);
                assert!(!write_int(at, scalar, 0));
            }
        }
        // SAFETY: as above.
        unsafe {
            assert_eq!(read_real(at, Scalar::I64), None);
            assert!(!write_real(at, Scalar::I64, 1.0));
        }
    }

    #[test]
    fn real32_takes_only_what_it_holds() {
        let mut memory = [0_u64; 1];
        let at = memory.as_mut_ptr().cast::<u8>();
        // SAFETY: `memory` holds eight bytes.
        unsafe {
            for value in [0.0, -0.0, 1.5, f64::INFINITY, f64::from(f32::MAX)] {
                assert!(write_real(at, Scalar::F32, value));
                assert_eq!(
                    read_real(at, Scalar::F32).map(f64::to_bits),
                    Some(value.to_bits())
                );
            }
            assert!(write_real(at, Scalar::F32, f64::NAN));
            assert!(read_real(at, Scalar::F32).is_some_and(f64::is_nan));
            assert!(!write_real(at, Scalar::F32, 0.1));
            assert!(!write_real(at, Scalar::F32, f64::MAX));
            assert!(write_real(at, Scalar::F64, 0.1));
            assert_eq!(read_real(at, Scalar::F64), Some(0.1));
        }
    }

    #[test]
    fn a_result_slot_and_memory_convert_both_ways() {
        for (scalar, value) in [
            (Scalar::I8, -5_i128),
            (Scalar::I16, -300),
            (Scalar::I32, -70_000),
            (Scalar::I64, i128::from(i64::MIN)),
            (Scalar::U8, 200),
            (Scalar::U16, 60_000),
            (Scalar::U32, 4_000_000_000),
            (Scalar::U64, i128::from(u64::MAX)),
        ] {
            let mut memory = [0_u64; 1];
            let mut slot = [0_u64; 1];
            let mut back = [0_u64; 1];
            // SAFETY: each array holds one slot and they are distinct.
            unsafe {
                assert!(write_int(memory.as_mut_ptr().cast(), scalar, value));
                widen(memory.as_ptr().cast(), scalar, slot.as_mut_ptr().cast());
                narrow(slot.as_ptr().cast(), scalar, back.as_mut_ptr().cast());
                assert_eq!(read_int(back.as_ptr().cast(), scalar), Some(value));
            }
        }
    }

    #[test]
    fn a_real32_is_a_double_in_a_result_slot() {
        let mut memory = [0_u64; 1];
        let mut slot = [0_u64; 1];
        let mut back = [0_u64; 1];
        // SAFETY: each array holds one slot and they are distinct.
        unsafe {
            assert!(write_real(memory.as_mut_ptr().cast(), Scalar::F32, 2.5));
            widen(
                memory.as_ptr().cast(),
                Scalar::F32,
                slot.as_mut_ptr().cast(),
            );
            assert_eq!(slot[0], 2.5_f64.to_bits());
            narrow(slot.as_ptr().cast(), Scalar::F32, back.as_mut_ptr().cast());
            assert_eq!(read_real(back.as_ptr().cast(), Scalar::F32), Some(2.5));
        }
    }

    #[test]
    fn a_pointer_survives_the_round_trip_with_its_provenance() {
        let target = 7_u8;
        let mut memory = [core::ptr::null::<u8>(); 1];
        let mut slot = [core::ptr::null::<u8>(); 2];
        let mut back = [core::ptr::null::<u8>(); 2];
        // SAFETY: each array holds at least one slot on every pointer width.
        unsafe {
            write_ptr(memory.as_mut_ptr().cast(), &raw const target);
            assert_eq!(read_ptr(memory.as_ptr().cast()).read(), 7);
            if size_of::<*const u8>() == SLOT {
                widen(
                    memory.as_ptr().cast(),
                    Scalar::Word,
                    slot.as_mut_ptr().cast(),
                );
                narrow(slot.as_ptr().cast(), Scalar::Word, back.as_mut_ptr().cast());
                assert_eq!(read_ptr(back.as_ptr().cast()).read(), 7);
            }
        }
    }
}
