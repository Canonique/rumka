// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

use rumka::{FromUmka, TypeRef, ValueRef};

struct Kept(&'static [u8]);

impl FromUmka for Kept {
    fn accepts(_: TypeRef<'_>) -> bool {
        true
    }
    fn from_umka(value: ValueRef<'_>) -> rumka::Result<Self> {
        value.bytes().map(Kept)
    }
}

fn main() {}
