// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! Native modules (UMIs): off unless the host asks, and loaded when it does.
//! The module is built here with the system's C compiler.

#![cfg(all(unix, not(miri)))]

use std::path::{Path, PathBuf};
use std::process::Command;

use rumka::{ErrorKind, Interpreter};

const SOURCE: &str = r#"
#include "umka_api.h"

UMKA_EXPORT void twice(UmkaStackSlot *params, UmkaStackSlot *result) {
    UmkaAPI *api = umkaGetAPI(umkaGetInstance(result));
    api->umkaGetResult(params, result)->intVal = 2 * api->umkaGetParam(params, 0)->intVal;
}
"#;

/// A folder holding the implementation library of `twice.um`.
fn folder() -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("native");
    std::fs::create_dir_all(&folder).expect("a folder");
    let source = folder.join("twice.c");
    std::fs::write(&source, SOURCE).expect("a source file");
    let suffix = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    let library = folder.join(format!("twice_{suffix}.umi"));
    let headers = Path::new(env!("CARGO_MANIFEST_DIR")).join("../rumka-sys/umka/src");
    let compiler = std::env::var_os("CC").unwrap_or_else(|| "cc".into());
    let status = Command::new(compiler)
        .args(["-shared", "-fPIC", "-I"])
        .arg(headers)
        .arg("-o")
        .arg(&library)
        .arg(&source)
        .status()
        .expect("a C compiler");
    assert!(status.success(), "the native module did not build");
    folder
}

#[test]
fn a_native_module_is_loaded_only_when_the_host_allows_it() {
    let folder = folder();
    let module = folder.join("twice.um").display().to_string();
    let main = folder.join("main.um").display().to_string();
    let build = || Interpreter::builder().module(&*module, "fn twice*(x: int): int");
    // A module given as a string is found by its path from the current folder,
    // so an absolute one is imported by that path.
    let program = format!("import \"{module}\"\nfn f*(): int {{ return twice::twice(21) }}");

    let error = build().compile(&main, &program).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Compile);
    assert!(
        error.message().contains("Unresolved prototype of twice"),
        "{error}"
    );

    // SAFETY: the only library the program can import is the one built above.
    let builder = unsafe { build().native_modules(true) };
    let interpreter = builder.compile(&main, &program).expect("the module loads");
    assert_eq!(interpreter.call::<i64>("f", ()).unwrap(), 42);
}

/// Umka 2.0 matches a module given as a string against the import path taken
/// from the current folder, not from the folder of the importing file.
#[test]
fn a_given_module_is_found_from_the_current_folder() {
    let build = || Interpreter::builder().module("sub/lib.um", "fn one*(): int { return 1 }");
    let program =
        |import: &str| format!("import \"{import}\"\nfn f*(): int {{ return lib::one() }}");

    let found = build()
        .compile("sub/main.um", &program("sub/lib.um"))
        .unwrap();
    assert_eq!(found.call::<i64>("f", ()).unwrap(), 1);

    let error = build()
        .compile("sub/main.um", &program("lib.um"))
        .unwrap_err();
    assert!(
        error.message().contains("file system access is off"),
        "{error}"
    );
}
