<!-- SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co> -->
<!-- SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0 -->

# Contributing to rUmka

## Building and testing

You need Rust 1.85 or later (the tools below may need a newer one) and a C compiler.

```sh
cargo nextest run --workspace
cargo test --workspace --doc
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

nextest runs each test in a process of its own, so a test of several interpreters has them all in one test. The tools
are for development only; nothing of them reaches the published packages or raises the library's minimum Rust version.

## Tests

| What | Where |
| --- | --- |
| Pure parts: slot memory, call frames, closure storage, errors, paths | unit tests in `crates/rumka/src/` |
| Behaviour: calls, host functions, conversions, errors, panics, lifetimes of interpreters and values | `crates/rumka-tests/tests/` |
| Umka's own test programs | `tests/umka_suite.rs`, from `crates/rumka-sys/umka/tests` |
| A host with its own module, on the example of a task runner | `tests/design.rs` |
| Faults of Umka that the build guards against | `tests/faults.rs` |
| What a program can reach: the file system switch, native modules | `tests/sandbox.rs`, `tests/native.rs` |
| The conversion traits called on every kind of value | `tests/probes.rs` |
| Properties (proptest); keep the file of regressions | `tests/properties.rs` |
| Snapshots (insta) of messages and values. Review changes with `cargo insta review` | `tests/snapshots/` |
| What must not compile (trybuild) | `tests/ui.rs`, `tests/ui/` |
| Benchmarks (criterion) | `benches/interpreter.rs` |

The expected messages of the trybuild test depend on the compiler, so it runs only when asked for, on the toolchain CI
pins: `cargo +1.100.1 nextest run -p rumka-tests --run-ignored only -E 'binary(ui)'`. To record new messages, set
`TRYBUILD=overwrite` and read the changes.

## Coverage

```sh
cargo llvm-cov nextest -p rumka -p rumka-tests --ignore-filename-regex 'rumka-(sys|tests)'
```

Line coverage of `rumka` is kept at 95 % or more.

## Soundness

The rules that keep the safe library sound, each of which a change must keep:

- Umka reports errors with `longjmp`. Every entry into it goes through the shim in `rumka-sys`, which has its own
  landing point, so that no jump crosses a frame of Rust. Do not call an `umka` function that can fail from Rust.
- No panic crosses C. Every callback catches it and hands it back once Umka has returned.
- While the host reads or writes a value in Umka's memory, nothing may run Umka code: the lock of the interpreter
  refuses it.
- Umka collects garbage only while it runs a program. A value the host keeps across a run is pinned.

Each tool sees a different part of this:

- **Miri** cannot run C, so it runs the unit tests only: typed reads and writes of slot memory, the layout of call
  frames, the storage and release of host closures, the capture of panics, paths and errors. Nothing that calls Umka is
  under Miri, and nothing stands in for Umka there.

  ```sh
  MIRIFLAGS=-Zmiri-strict-provenance cargo +nightly-2026-11-30 miri test -p rumka --lib
  ```

- **AddressSanitizer** runs all tests with Umka and the shim instrumented as well, and finds invalid accesses and leaks:

  ```sh
  CC=clang CFLAGS_x86_64_unknown_linux_gnu="-fsanitize=address -fno-omit-frame-pointer -g" \
  RUSTFLAGS=-Zsanitizer=address ASAN_OPTIONS=detect_leaks=1 \
  cargo +nightly-2026-11-30 nextest run --workspace --target x86_64-unknown-linux-gnu
  ```

- **Valgrind** (memcheck) also sees reads of uninitialised memory, which AddressSanitizer does not:

  ```sh
  CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="valgrind --error-exitcode=99 --leak-check=full \
  --errors-for-leak-kinds=definite,indirect --track-origins=yes" PROPTEST_CASES=30 RUMKA_SLOW_TESTS=1 \
  cargo nextest run --workspace --profile valgrind
  ```

  `RUMKA_SLOW_TESTS` shortens the loops of the tests. There are no suppressions.

**Loom** does not apply: the crates have no atomics, no locks and no `unsafe impl` of `Send` or `Sync`, and there is no
handle to stop a program from another thread.

## Fuzzing

The bodies of the targets are in `fuzz/targets`, with a main for each of libFuzzer (`fuzz/fuzz_targets`), AFL++
(`fuzz/afl`) and honggfuzz (`fuzz/honggfuzz`):

| Target | What it does |
| --- | --- |
| `compile` | Compiles the text, with a module and host functions to use. Nothing of it runs. |
| `values` | Sends values through calls of a fixed program and checks that they come back. |

No target gives a program the file system or native modules. All share `fuzz/seeds`, with Umka's test and example
programs added for `compile`, and `fuzz/umka.dict`. `tools/fuzz` builds and runs them:

```sh
tools/fuzz list
tools/fuzz run libfuzzer compile 60 target/fuzz/state/libfuzzer-compile
tools/fuzz mutants target/mutants
```

## Mutation testing

```sh
git diff main > target/change.diff && cargo mutants --package rumka --test-package rumka,rumka-tests \
    --test-tool nextest --in-diff target/change.diff
```

The full run (`tools/fuzz mutants`) is weekly in CI. A surviving mutant gets a test or a note here on why it changes
nothing.

One mutant is found by its timeout alone: `Budget::take` returning `Ok(())` removes the limit on how far a value may
unfold, so the test of values that refer to themselves never ends.

## The vendored Umka and the bindings

`crates/rumka-sys/umka` holds `LICENSE`, `src`, `tests` and `examples` of the release named in
`crates/rumka-sys/vendor.txt`, unmodified. **Do not patch it**: report faults upstream and guard against them in the
shim, the build or the safe library, as `build.rs` does for the stack of the code generator. `tools/vendor-umka.sh check` compares it with the release archive.

To take a new release, change `vendor.txt`, run `tools/vendor-umka.sh update`, generate the bindings again with
bindgen 0.72.1 (`tools/bindings.sh`, which needs libclang), and read the diff of the C sources: the shim uses internal
structures of Umka, and the safe library relies on the behaviour its comments name.

## Licenses

`rumka` and everything else is `BSD-3-Clause OR CC0-1.0`; `rumka-sys` is `BSD-2-Clause`. Each file says which. The
license files of a published crate are copies of those in `LICENSES/`; CI compares them.

By contributing, you confirm that you have the right to submit your contribution, and you agree that it is licensed under
the license of the part it belongs to.

## Writing

Comments and documentation are in plain, precise English (en-US). Every `unsafe` block has a `// SAFETY:` comment that
says why it holds.
