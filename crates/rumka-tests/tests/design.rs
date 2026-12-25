// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0

//! What a host with its own module needs, on the example of a task runner: an
//! injected module, methods that chain, variadic and optional parameters, and
//! errors that name the line of the user's file. Nothing of rumka knows it.

use std::cell::RefCell;
use std::rc::Rc;

use rumka::{Context, ErrorKind, Interpreter, Result};

/// The module the host gives: Umka types and methods over functions of the host.
const OUTIL: &str = r#"
type Task* = struct { id: int }

fn hostCall(what: str, id: int, args: []str)
fn hostTask(name: str): int

fn vars*(name, value: str) { hostCall("vars", -1, []str{name, value}) }
fn shVar*(name, command: str) { hostCall("shVar", -1, []str{name, command}) }
fn env*(name, value: str) { hostCall("env", -1, []str{name, value}) }
fn dotenv*(path: str) { hostCall("dotenv", -1, []str{path}) }
fn output*(mode: str) { hostCall("output", -1, []str{mode}) }
fn set*(options: ..str) { hostCall("set", -1, options) }
fn include*(name, path: str, optional: bool = false) {
    hostCall("include", -1, []str{name, path, optional ? "optional" : "required"})
}
fn os*(): str { return "linux" }

fn task*(name: str): ^Task {
    t := new(Task)
    t.id = hostTask(name)
    return t
}

fn (t: ^Task) add(what: str, args: []str): ^Task {
    hostCall(what, t.id, args)
    return t
}
fn (t: ^Task) deps*(names: ..str): ^Task { return t.add("deps", names) }
fn (t: ^Task) desc*(text: str): ^Task { return t.add("desc", []str{text}) }
fn (t: ^Task) summary*(text: str): ^Task { return t.add("summary", []str{text}) }
fn (t: ^Task) srcs*(patterns: ..str): ^Task { return t.add("srcs", patterns) }
fn (t: ^Task) exclude*(patterns: ..str): ^Task { return t.add("exclude", patterns) }
fn (t: ^Task) gens*(patterns: ..str): ^Task { return t.add("gens", patterns) }
fn (t: ^Task) requireVar*(name: str, values: []str): ^Task {
    return t.add("requireVar", append([]str{name}, values))
}
fn (t: ^Task) cmd*(command: str): ^Task { return t.add("cmd", []str{command}) }
fn (t: ^Task) defer*(command: str): ^Task { return t.add("defer", []str{command}) }
fn (t: ^Task) precondition*(command, message: str): ^Task {
    return t.add("precondition", []str{command, message})
}
fn (t: ^Task) prompt*(question: str): ^Task { return t.add("prompt", []str{question}) }
fn (t: ^Task) env*(name, value: str): ^Task { return t.add("env", []str{name, value}) }
"#;

/// The example of the design, with the two changes it needs to compile: one
/// `import` clause, which the host writes in place of the user's, and no named
/// argument.
const FILE: &str = r#"// Outil.um; Outil adds `import "outil.um"` itself
import "std.um"

fn main() {
    outil::vars("BUILD_DIR", "build")
    outil::vars("MODE", "debug")
    outil::shVar("COMMIT", "git rev-parse --short HEAD")
    outil::env("CC", "clang")
    outil::dotenv(".env")
    outil::output("prefixed")
    outil::set("errexit", "pipefail")
    outil::include("docs", "./docs", true)

    outil::task("default").deps("build")

    build := outil::task("build")
    build.desc("Compile the program")
    build.summary("Compiles every C file of src/ into ${{ BUILD_DIR }}/app.")
    build.srcs("src/**/*.c").exclude("src/gen/**")
    build.gens("${{ BUILD_DIR }}/app${{ exeExt() }}")
    build.requireVar("MODE", {"debug", "release"})
    build.cmd("mkdir -p ${{ BUILD_DIR }}")
    build.cmd("$CC -o ${{ BUILD_DIR }}/app${{ exeExt() }} src/*.c")
    build.defer("rm -f ${{ BUILD_DIR }}/*.tmp")

    test := outil::task("test").deps("build")
    for _, suite in []str{"unit", "integration"} {
        test.cmd("${{ BUILD_DIR }}/app --suite=" + suite)
    }

    release := outil::task("release:*")
    release.desc("Tag a release, such as `outil release:1.2.0`")
    release.precondition("git diff --quiet", "The tree has changes")
    release.prompt("Tag ${{ MATCH }} at ${{ COMMIT }}?")
    release.cmd("git tag v${{ MATCH }}")

    outil::task("clean").cmd("rm -rf ${{ BUILD_DIR }}")

    if outil::os() == "windows" {
        outil::task("installer").deps("build").cmd("makensis installer.nsi")
    }
    if std::getenv("CI") != "" {
        build.env("CFLAGS", "-Werror")
    }
}
"#;

/// One call of the file, with the line of the user's file it came from.
#[derive(Debug)]
struct Call {
    what: String,
    task: Option<String>,
    args: Vec<String>,
    line: u32,
}

#[derive(Debug, Default)]
struct Model {
    tasks: Vec<String>,
    calls: Vec<Call>,
}

/// The line of the innermost frame that is in the user's file.
fn user_line(context: &Context<'_>) -> u32 {
    context
        .call_stack()
        .iter()
        .find(|frame| frame.file == "Outil.um")
        .map_or(0, |frame| frame.line)
}

/// Umka takes one `import` clause in a file, so the module is added to the one
/// the file has, which keeps every line where it was.
fn inject(source: &str) -> String {
    source.replacen("import \"std.um\"", "import (\"outil.um\"; \"std.um\")", 1)
}

fn read(source: &str) -> (Result<()>, Model) {
    let model = Rc::new(RefCell::new(Model::default()));
    let (calls, tasks) = (Rc::clone(&model), Rc::clone(&model));
    let result = Interpreter::builder()
        // As the design decides: no sandbox.
        .file_system(true)
        .module("outil.um", OUTIL)
        .register_with_context(
            "hostCall",
            move |context: &Context<'_>, what: String, id: i64, args: Vec<String>| {
                let mut model = calls.borrow_mut();
                let task = usize::try_from(id).ok().map(|id| model.tasks[id].clone());
                let line = user_line(context);
                model.calls.push(Call {
                    what,
                    task,
                    args,
                    line,
                });
            },
        )
        .register("hostTask", move |name: String| -> Result<i64, String> {
            let mut model = tasks.borrow_mut();
            if model.tasks.contains(&name) {
                return Err(format!("the task `{name}` is there already"));
            }
            model.tasks.push(name);
            Ok(i64::try_from(model.tasks.len() - 1).expect("few tasks"))
        })
        .compile("Outil.um", &inject(source))
        .and_then(|interpreter| interpreter.run());
    let model = Rc::into_inner(model).expect("the interpreter is gone");
    (result, model.into_inner())
}

#[test]
fn the_file_builds_a_model() {
    let (result, model) = read(FILE);
    result.expect("the file runs");
    assert_eq!(
        model.tasks,
        ["default", "build", "test", "release:*", "clean"]
    );
    let of = |task: &str, what: &str| -> Vec<&Call> {
        model
            .calls
            .iter()
            .filter(|call| call.task.as_deref() == Some(task) && call.what == what)
            .collect()
    };
    let commands: Vec<&str> = of("test", "cmd")
        .iter()
        .map(|call| call.args[0].as_str())
        .collect();
    assert_eq!(
        commands,
        [
            "${{ BUILD_DIR }}/app --suite=unit",
            "${{ BUILD_DIR }}/app --suite=integration"
        ]
    );
    assert_eq!(
        of("build", "requireVar")[0].args,
        ["MODE", "debug", "release"]
    );
    assert_eq!(of("build", "exclude")[0].args, ["src/gen/**"]);
    assert_eq!(of("build", "exclude")[0].line, 19);
    let ci = std::env::var_os("CI").is_some_and(|value| !value.is_empty());
    assert_eq!(of("build", "env").len(), usize::from(ci));
    let include = model
        .calls
        .iter()
        .find(|call| call.what == "include")
        .expect("include");
    assert_eq!(include.args, ["docs", "./docs", "optional"]);
    assert_eq!(include.line, 12);
    let set = model.calls.iter().find(|call| call.what == "set");
    assert_eq!(set.expect("set").args, ["errexit", "pipefail"]);
}

#[test]
fn an_error_of_the_host_names_the_line_of_the_file() {
    let source = FILE.replace(
        "outil::task(\"clean\")",
        "outil::task(\"clean\"); outil::task(\"build\")",
    );
    let (result, _) = read(&source);
    let error = result.expect_err("the task is there already");
    assert_eq!(error.kind(), ErrorKind::Host);
    assert_eq!(error.message(), "the task `build` is there already");
    let frame = error
        .call_stack()
        .iter()
        .find(|frame| frame.file == "Outil.um")
        .expect("a frame of the file");
    assert_eq!((frame.function.as_str(), frame.line), ("main", 37));
}

#[test]
fn a_compile_error_names_the_line_of_the_file() {
    let source = FILE.replace("build.defer(", "build.deferred(");
    let (result, _) = read(&source);
    let error = result.expect_err("there is no such method");
    let location = error.location().expect("a location");
    assert_eq!((location.file.as_str(), location.line), ("Outil.um", 24));
}

/// The two forms of the design that Umka does not have.
#[test]
fn what_the_example_of_the_design_cannot_say() {
    let second_import = format!("import \"outil.um\" {FILE}");
    let error = Interpreter::builder()
        .module("outil.um", "fn os*(): str { return \"linux\" }")
        .compile("Outil.um", &second_import)
        .expect_err("two import clauses");
    assert_eq!(error.message(), "Declaration expected but import found");

    let named = FILE.replace("\"./docs\", true)", "\"./docs\", optional: true)");
    let (result, _) = read(&named);
    let error = result.expect_err("no named arguments");
    assert_eq!(error.message(), "Unknown identifier optional");
}
