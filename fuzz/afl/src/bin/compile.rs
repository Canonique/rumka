// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! The AFL++ main of the `compile` target.

fn main() {
    afl::fuzz!(|data: &[u8]| rumka_fuzz_targets::compile(data));
}
