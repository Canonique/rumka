// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! Faults of Umka 2.0 that rumka guards against or has to live with.

#[cfg(unix)]
use std::{path::Path, process::Command};

use rumka::{ErrorKind, Interpreter};

/// Programs that make the code generator push past the 128 entries of its stack.
fn overflowing(which: &str, depth: usize) -> String {
    let body = match which {
        "switch" => {
            let cases: Vec<String> = (0..depth).map(|n| n.to_string()).collect();
            format!("x := 1\n switch x {{ case {}: }}", cases.join(", "))
        }
        "ternary" => format!("x := {}0", "true ? 1 : ".repeat(depth)),
        "and" => format!(
            "x := {}true{}",
            "true && (".repeat(depth),
            ")".repeat(depth)
        ),
        other => panic!("no program {other}"),
    };
    format!("fn main() {{\n {body}\n}}\n")
}

#[test]
fn what_fits_the_code_generator_compiles() {
    for which in ["switch", "ternary", "and"] {
        let source = overflowing(which, 120);
        Interpreter::builder()
            .compile("main.um", &source)
            .expect("fits");
    }
}

/// Umka 2.0 writes past a fixed array here. The build of rumka-sys adds the
/// missing check, so it is an error of the program.
#[test]
fn what_does_not_fit_the_code_generator_is_a_compile_error() {
    for which in ["switch", "ternary", "and"] {
        for depth in [129, 300, 5000] {
            let error = Interpreter::builder()
                .compile("main.um", &overflowing(which, depth))
                .expect_err("does not fit");
            assert_eq!(error.kind(), ErrorKind::Compile, "{which} {depth}");
            // Umka may refuse deep parentheses as blocks before that.
            assert!(
                error.message().contains("nest"),
                "{which} {depth}: {}",
                error.message()
            );
        }
    }
}

/// Umka 2.0 reads the current folder into 256 bytes and crashes on a longer one.
/// rumka refuses it first, and refuses a current folder that is gone.
#[cfg(unix)]
#[test]
fn a_current_folder_umka_cannot_hold_is_refused() {
    const NAME: &str = "a_current_folder_umka_cannot_hold_is_refused";
    let refusal = || {
        let error = Interpreter::new("main.um", "fn main() {}").unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Refused);
        error.message().to_owned()
    };
    match std::env::var("RUMKA_FOLDER").as_deref() {
        Ok("long") => {
            assert!(refusal().contains("longer than Umka holds"));
            return;
        }
        Ok("gone") => {
            let here = std::env::current_dir().expect("a current folder");
            std::fs::remove_dir(here).expect("an empty folder");
            assert!(refusal().starts_with("there is no current folder"));
            return;
        }
        _ => {}
    }
    let base = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let long = base
        .join("a".repeat(100))
        .join("b".repeat(100))
        .join("c".repeat(100));
    let exe = std::env::current_exe().expect("the test program");
    for (which, folder) in [("long", long), ("gone", base.join("gone"))] {
        std::fs::create_dir_all(&folder).expect("a folder");
        let status = Command::new(&exe)
            .args(["--exact", NAME, "--test-threads=1"])
            .current_dir(&folder)
            .env("RUMKA_FOLDER", which)
            .status()
            .expect("the test program runs");
        assert!(status.success(), "{which}: {status}");
    }
}
