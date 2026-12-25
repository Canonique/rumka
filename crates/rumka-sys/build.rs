// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-2-Clause

//! Builds the vendored Umka and the C shim of rumka with the `cc` crate.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// The library of Umka: every file of `src/` but `umka.c`, the command-line
/// program, and `umka_gen.c`, which is built from a copy with a check added.
const SOURCES: [&str; 12] = [
    "umka_api.c",
    "umka_common.c",
    "umka_compiler.c",
    "umka_const.c",
    "umka_decl.c",
    "umka_expr.c",
    "umka_ident.c",
    "umka_lexer.c",
    "umka_runtime.c",
    "umka_stmt.c",
    "umka_types.c",
    "umka_vm.c",
];

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let umka = manifest.join("umka").join("src");
    let shim = manifest.join("shim");
    let os = env::var("CARGO_CFG_TARGET_OS").expect("set by cargo");
    let environment = env::var("CARGO_CFG_TARGET_ENV").expect("set by cargo");
    let arch = env::var("CARGO_CFG_TARGET_ARCH").expect("set by cargo");

    println!("cargo::rerun-if-changed=umka/src");
    println!("cargo::rerun-if-changed=shim");
    println!("cargo::metadata=include={}", umka.display());

    let configure = |build: &mut cc::Build| {
        build
            .include(&umka)
            .include(&shim)
            // A static library: no dllexport or dllimport on Windows.
            .define("UMKA_STATIC", None)
            .define("UMKA_BUILD", None)
            // Lets a host that asks for it load native modules (UMIs).
            .define("UMKA_EXT_LIBS", None)
            // As Umka's own builds do, in every profile: the VM is unusably slow without it.
            .opt_level(3)
            // Umka casts between pointer types that may not alias in ISO C.
            .flag_if_supported("-fno-strict-aliasing")
            // Scripts choose the operands of its signed arithmetic: let it wrap.
            .flag_if_supported("-fwrapv")
            .flag_if_supported("-fvisibility=hidden");
        if environment == "msvc" {
            build.define("_CRT_SECURE_NO_WARNINGS", None);
        } else {
            build.std("gnu11");
        }
        // Umka's own build aligns 64-bit values to 8 bytes on 32-bit x86, and its types assume it.
        if arch == "x86" {
            build.flag_if_supported("-malign-double");
        }
    };

    // The shim goes first: it refers to Umka, and the linker reads the libraries in this order.
    let mut build = cc::Build::new();
    configure(&mut build);
    build.file(shim.join("rumka_shim.c")).compile("rumka_shim");

    let mut build = cc::Build::new();
    configure(&mut build);
    trap_out_of_bounds(&mut build);
    build
        .files(SOURCES.iter().map(|file| umka.join(file)))
        .file(checked_generator(&umka))
        // Upstream sources, built as released.
        .warnings(false)
        .compile("umka");

    match os.as_str() {
        // musl has both in libc, and FreeBSD has dlopen there.
        "linux" if environment == "gnu" => {
            println!("cargo::rustc-link-lib=dl");
            println!("cargo::rustc-link-lib=m");
        }
        "freebsd" => println!("cargo::rustc-link-lib=m"),
        _ => {}
    }
}

/// A copy of Umka's code generator that checks the room on its stack.
///
/// Umka 2.0 pushes past the 128 entries for a `switch` of 128 case values or 128
/// nested ternaries. The copy reports an error of the program there, as Umka
/// does for blocks that nest too deep. The vendored file stays as released, and
/// the build fails if a new release changes the line.
fn checked_generator(umka: &Path) -> PathBuf {
    const PUSH: &str = "    gen->stack[++gen->top] = gen->ip;\n";
    const CHECK: &str = "    if (gen->top + 1 >= MAX_BLOCK_NESTING)\n        \
        gen->error->handler(gen->error->context, \"Too many case values or nested conditions\");\n";

    let source = umka.join("umka_gen.c");
    let text = fs::read_to_string(&source)
        .expect("umka_gen.c is part of the package")
        .replace("\r\n", "\n");
    assert_eq!(
        text.matches(PUSH).count(),
        1,
        "the push of Umka's code generator has changed: see build.rs"
    );
    let copy = PathBuf::from(env::var_os("OUT_DIR").expect("set by cargo")).join("umka_gen.c");
    fs::write(&copy, text.replace(PUSH, &format!("{CHECK}{PUSH}")))
        .expect("the output folder is writable");
    copy
}

/// Makes an index past the end of any other fixed array of Umka's end the
/// process instead of reading or writing there. GCC and Clang can check this
/// without a runtime library; MSVC cannot.
fn trap_out_of_bounds(build: &mut cc::Build) {
    // GCC before 13 knows only the second spelling.
    let trap = [
        "-fsanitize-trap=bounds",
        "-fsanitize-undefined-trap-on-error",
    ]
    .into_iter()
    .find(|flag| build.is_flag_supported(flag).unwrap_or(false));
    if let Some(trap) = trap {
        build.flag("-fsanitize=bounds").flag(trap);
    }
}
