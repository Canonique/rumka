// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! What a program can reach with file system access off, which is the default.
//! The same program with access on shows that each attempt is a real one.

use std::path::Path;

use rumka::Interpreter;

/// Reports what each way out of the interpreter gave.
const PROGRAM: &str = r#"
import "std.um"

fn reach*(present: str, absent: str): str {
    f, opened := std::fopen(present, "r")
    if opened.code == 0 { std::fclose(f) }
    g, made := std::fopen(absent, "w")
    if made.code == 0 { std::fclose(g) }
    removed := std::remove(present)
    return sprintf("open %v, create %v, remove %v, system %v, PATH %v",
        opened.code == 0, made.code == 0, removed.code == 0, std::system("exit 0"), std::getenv("PATH") != "")
}
"#;

#[cfg(not(miri))]
#[test]
fn file_system_access_off_gives_no_files_commands_or_environment() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("sandbox");
    std::fs::create_dir_all(&folder).expect("a folder");
    let present = folder.join("present");
    let absent = folder.join("absent");
    let _ = std::fs::remove_file(&absent);
    std::fs::write(&present, "text").expect("a file");
    let arguments = || (present.display().to_string(), absent.display().to_string());

    let closed = Interpreter::new("main.um", PROGRAM).unwrap();
    assert_eq!(
        closed.call::<String>("reach", arguments()).unwrap(),
        "open false, create false, remove false, system -1, PATH false"
    );
    assert!(present.exists());
    assert!(!absent.exists());

    let open = Interpreter::builder()
        .file_system(true)
        .compile("main.um", PROGRAM)
        .unwrap();
    assert_eq!(
        open.call::<String>("reach", arguments()).unwrap(),
        "open true, create true, remove true, system 0, PATH true"
    );
    assert!(!present.exists());
    assert!(absent.exists());
}
