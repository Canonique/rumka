// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

use rumka::{FromUmka, TypeRef, ValueRef};

struct Kept(ValueRef<'static>);

impl FromUmka for Kept {
    fn accepts(_: TypeRef<'_>) -> bool {
        true
    }
    fn from_umka(value: ValueRef<'_>) -> rumka::Result<Self> {
        Ok(Kept(value))
    }
}

fn main() {}
