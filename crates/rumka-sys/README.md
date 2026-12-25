<!-- SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co> -->
<!-- SPDX-License-Identifier: BSD-2-Clause -->

# rumka-sys

[Umka](https://github.com/vtereshkov/umka-lang) 2.0, the embeddable scripting language by Vasiliy Tereshkov, built
from source, with raw bindings. Use [`rumka`](https://github.com/Canonique/rumka), the safe library on top of it,
unless you have a reason not to. This is not a project of Umka's author.

The crate builds Umka's library with the `cc` crate and needs a C compiler; it needs no libclang. `umka/` holds the
files of the release named in `vendor.txt`, as released; the build adds one bounds check to a copy of `umka_gen.c` (see
`build.rs`). `shim/` holds a few functions that give every entry into Umka
its own landing point for errors, which Umka reports with `longjmp`, so that it never jumps over frames of the host.

The bindings cover Umka's `umka_api.h` and the functions of the shim. They are unsafe in the ways the C is: read the
comments of `shim/rumka_shim.h` before using them, and see the safe library's notes on untrusted programs.

`rumka-sys` has a version of its own; the build metadata names the Umka it carries. It sets `links = "umka"`, and
gives build scripts that depend on it the folder of Umka's headers as `DEP_UMKA_INCLUDE`.

License: BSD-2-Clause, as Umka. See `THIRD-PARTY-NOTICES.md` and `PATENTS.md`.
