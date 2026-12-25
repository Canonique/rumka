// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! The libFuzzer main of the `compile` target.

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| rumka_fuzz_targets::compile(data));
