// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! The parameter frame of a call into Umka. Pure memory handling, checked by miri.

/// The slots Umka keeps in front of the parameters.
const HEADER: usize = 4;

/// Zeroed storage for the parameters of one call, with the header in front.
pub(crate) struct Frame {
    slots: Box<[u64]>,
}

impl Frame {
    /// A frame for `param_slots` slots of parameters.
    pub(crate) fn new(param_slots: usize) -> Self {
        Frame {
            slots: vec![0; HEADER + param_slots].into_boxed_slice(),
        }
    }

    /// The first parameter slot, where Umka's `UmkaFuncContext::params` points.
    pub(crate) fn params(&mut self) -> *mut u64 {
        // SAFETY: the frame holds at least `HEADER` slots, so this is within it
        // or one past its end. The pointer covers the header too, which Umka
        // reaches with negative offsets.
        unsafe { self.slots.as_mut_ptr().add(HEADER) }
    }

    /// The parameter at `slot`, `None` unless `bytes` bytes from it are within
    /// the parameters.
    pub(crate) fn at(&mut self, slot: usize, bytes: usize) -> Option<*mut u8> {
        let params = self.slots.len() - HEADER;
        let end = slot.checked_mul(8)?.checked_add(bytes)?;
        if slot > params || end > params * 8 {
            return None;
        }
        // SAFETY: `slot * 8` is within the parameters, as just checked.
        Some(unsafe { self.params().add(slot).cast() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parameters_follow_the_header() {
        let mut frame = Frame::new(3);
        let params = frame.params();
        // SAFETY: the pointer may be moved back over the header and forward over
        // the three parameter slots.
        unsafe {
            params.sub(HEADER).write(1);
            params.add(2).write(2);
        }
        assert_eq!(frame.slots[0], 1);
        assert_eq!(frame.slots[HEADER + 2], 2);
    }

    #[test]
    fn a_parameter_must_lie_within_the_frame() {
        let mut frame = Frame::new(3);
        assert!(frame.at(0, 24).is_some());
        assert!(frame.at(2, 8).is_some());
        assert!(frame.at(3, 0).is_some());
        assert!(frame.at(2, 9).is_none());
        assert!(frame.at(3, 1).is_none());
        assert!(frame.at(4, 0).is_none());
        assert!(frame.at(usize::MAX, 8).is_none());
        assert!(frame.at(1, usize::MAX).is_none());
    }

    #[test]
    fn a_call_without_parameters_has_a_header_only() {
        let mut frame = Frame::new(0);
        assert!(frame.at(0, 0).is_some());
        assert!(frame.at(0, 1).is_none());
    }
}
