// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! Umka's own test programs, run through rUmka. They are those of the vendored
//! release, in `rumka-sys/umka/tests`, and are not part of a published package.
//!
//! They run in a process of their own, in a copy of that folder: they write
//! files, and their output is that of C's `printf`.

use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use rumka::{ErrorKind, Interpreter};

const CHILD: &str = "RUMKA_SUITE_CHILD";
const BEGIN: &str = "--- the program begins ---\n";
const END: &str = "--- the program ends ---\n";

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("a folder");
    for entry in fs::read_dir(from).expect("the tests of Umka") {
        let entry = entry.expect("an entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("a type").is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copied");
        }
    }
}

/// A fresh copy of Umka's tests for the test `name`.
fn folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&folder);
    copy(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../rumka-sys/umka/tests"),
        &folder,
    );
    folder
}

/// Runs the test `name` again, in `folder`, and gives what it wrote between the
/// markers.
fn in_child(name: &str, folder: &Path) -> String {
    let output = Command::new(std::env::current_exe().expect("the test program"))
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .current_dir(folder)
        .output()
        .expect("the test program runs");
    let text = String::from_utf8_lossy(&output.stdout).replace('\r', "");
    assert!(
        output.status.success(),
        "{}\n{text}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let (_, rest) = text.split_once(BEGIN).expect("the beginning");
    let (program, _) = rest.split_once(END).expect("the end");
    program.to_owned()
}

fn marker(text: &str) {
    let mut out = std::io::stdout();
    out.write_all(text.as_bytes()).expect("written");
    out.flush().expect("flushed");
}

/// Umka's `all.um` prints what `expected.log` says, but for the part that needs a
/// native library.
#[test]
#[cfg_attr(miri, ignore)]
fn all_um_prints_what_umka_expects() {
    const NAME: &str = "all_um_prints_what_umka_expects";
    if std::env::var_os(CHILD).is_some() {
        // Blank lines in place of the ones removed: the program prints its own
        // line numbers.
        let source: String = fs::read_to_string("all.um")
            .expect("all.um")
            .lines()
            .map(|line| {
                if line.contains("extlib") || line.contains("External libraries") {
                    "\n".to_owned()
                } else {
                    format!("{line}\n")
                }
            })
            .collect();
        let interpreter = Interpreter::builder()
            .file_system(true)
            // As the program `umka` does, which gives the name of the file.
            .args(["all.um"])
            .compile("all.um", &source)
            .expect("compiles");
        marker(BEGIN);
        let result = interpreter.run();
        marker(END);
        result.expect("runs");
        return;
    }
    let folder = folder(NAME);
    let printed = in_child(NAME, &folder);
    let expected = fs::read_to_string(folder.join("expected.log"))
        .expect("expected.log")
        .replace('\r', "");
    let (before, rest) = expected
        .split_once("\n\n>>> External libraries\n")
        .expect("the part of the native library");
    let (_, after) = rest.split_once("\n\n>>> Fuzz\n").expect("what follows it");
    let expected = format!("{before}\n\n>>> Fuzz\n{after}");
    for (number, (got, wanted)) in printed.lines().zip(expected.lines()).enumerate() {
        assert_eq!(got, wanted, "line {}", number + 1);
    }
    assert_eq!(printed.lines().count(), expected.lines().count());
}

/// Every case of Umka's `negative.um`: what has to fail to compile, fail when it
/// runs, warn, or do neither.
#[test]
#[cfg_attr(miri, ignore)]
fn the_cases_of_negative_um() {
    const NAME: &str = "the_cases_of_negative_um";
    if std::env::var_os(CHILD).is_none() {
        let report = in_child(NAME, &folder(NAME));
        let (count, failures) = report.split_once('\n').expect("a count");
        assert_eq!(failures, "", "of {count} cases");
        assert!(count.parse::<u32>().expect("a number") > 50, "{count}");
        return;
    }
    let mut source = fs::read_to_string("negative.um").expect("negative.um");
    source.push_str(
        "\nfn rumkaCount*(): int { return len(cases) }\n\
         fn rumkaCase*(i: int): (int, str, str) {\n\
             c := cases[i]; return int(c.kind), c.message, c.source\n\
         }\n",
    );
    let folder = std::env::current_dir().expect("a folder");
    let file = folder.join("negative.tmp.um");
    let file = file.to_str().expect("UTF-8");
    let suite = Interpreter::builder()
        .file_system(true)
        .compile(file, &source)
        .expect("negative.um compiles");
    let count: i64 = suite.call("rumkaCount", ()).expect("a count");

    let mut failures = String::new();
    for index in 0..count {
        let (kind, message, source): (i64, String, String) =
            suite.call("rumkaCase", (index,)).expect("a case");
        let compiled = Interpreter::builder()
            .file_system(true)
            .compile(file, &source);
        // The values of `Kind` in negative.um, in order.
        let passed = match (kind, compiled) {
            (0, Err(error)) => {
                error.kind() == ErrorKind::Compile && error.message().contains(&message)
            }
            // An `exit()`, as of a failed `std::assert`, is told from an error.
            (1, Ok(program)) => program.run().is_err_and(|error| {
                matches!(error.kind(), ErrorKind::Runtime | ErrorKind::Exit)
                    && error.message().contains(&message)
            }),
            (2, Ok(program)) => program
                .warnings()
                .iter()
                .any(|warning| warning.message.contains(&message)),
            (3, Ok(program)) => !program
                .warnings()
                .iter()
                .any(|warning| warning.message.contains(&message)),
            (4, Ok(program)) => program.run().is_ok(),
            _ => false,
        };
        if !passed {
            writeln!(
                failures,
                "case {index}, kind {kind}, {message:?}:\n{source}"
            )
            .expect("a String");
        }
    }
    marker(BEGIN);
    marker(&format!("{count}\n{failures}"));
    marker(END);
}
