<!-- SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co> -->
<!-- SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0 -->

# rUmka

The name is where it comes from: `r` is Rust, before Umka. This is not a project of Umka's author.

rUmka is [Umka](https://github.com/vtereshkov/umka-lang), the embeddable, statically typed scripting language by
Vasiliy Tereshkov, for Rust: a general-purpose library by Canonique.

| Crate | What it is |
| --- | --- |
| `rumka` | The safe library. |
| `rumka-sys` | Umka 2.0 as it was released, built from source, with a small C shim and raw bindings. |

```rust
use rumka::{Function, Interpreter};

fn main() -> rumka::Result<()> {
    let interpreter = Interpreter::builder()
        .register("greet", |name: String| format!("hello, {name}"))
        .register("apply", |f: Function, x: i64| f.call::<i64>((x,)))
        .compile(
            "main.um",
            r#"
            fn greet(name: str): str
            fn apply(f: fn (x: int): int, x: int): int

            fn welcome*(names: []str): []str {
                out := []str{}
                for _, name in names { out = append(out, greet(name)) }
                return out
            }

            fn scaled*(x, factor: int): int {
                return apply(fn (x: int): int |factor| { return factor * x }, x)
            }

            fn average*(x: []int): int {
                sum := 0
                for _, v in x { sum += v }
                return sum / len(x)
            }
            "#,
        )?;

    let greetings: Vec<String> = interpreter.call("welcome", (vec!["Ada", "Linus"],))?;
    assert_eq!(greetings, ["hello, Ada", "hello, Linus"]);
    assert_eq!(interpreter.call::<i64>("scaled", (14, 3))?, 42);

    let error = interpreter.call::<i64>("average", (Vec::<i64>::new(),)).unwrap_err();
    assert_eq!(error.to_string(), "main.um:18: Division by zero");
    Ok(())
}
```

## Using it

The crates are in Canonique's registry, which `.cargo/config.toml` names:

```toml
[registries.canonique]
index = "sparse+https://rustregistry.canonique.co/index/"
```

```toml
[dependencies]
rumka = { version = "0.1", registry = "canonique" }
```

## What it does

- Compiles a program from a string, with further modules from strings, and runs `main` or any exported function.
- Gives a program Rust functions and closures. The prototype the program declares is checked against the Rust types
  when it is compiled. A function can take a `Context`, to see where it was called from and to call back.
- Holds the program's functions and closures as `Function` values, to call later.
- Converts integers, reals, booleans, characters, strings, arrays, dynamic arrays, maps, structures, tuples,
  pointers, `any` and `fn` values. The types are checked before anything runs, numbers are range checked, and nothing
  is reinterpreted.
- Passes command-line arguments, and switches Umka's file system access and native modules, both off by default.
- Reports errors with their kind, message, file, line, function and call stack, the column for compile errors, and
  the compiler's warnings.

A `Value` holds any result whose type the host does not know. `FromUmka` and `ToUmka` can be implemented for types of
your own.

## Untrusted programs

**rUmka is not a sandbox**, and nothing here shows Umka to be one. Treat a program as code of the host: run only
programs you trust, or run the interpreter in a process of its own under the restrictions of the operating system.
What is known about Umka 2.0:

- Its compiler has a fixed stack that a `switch` with 128 case values or 128 nested conditions overflows. `rumka-sys`
  adds the missing check, so such a program has a compile error. Any other index past a fixed array **aborts the
  process** when built with GCC or Clang; MSVC has no such check.
- A `str` has a 32-bit length. From reading the code, `+=` past 2 GiB writes out of bounds.
- A program takes as much memory as it likes, and can run without end.
- With `file_system` off, which is the default, a program has no files, commands or environment variables and no
  `import` from disk. It still reads and writes the standard streams. With it on, a program can do what the host can.
- A native module (`native_modules`, an `unsafe` switch) is machine code with the rights of the host. With the switch
  on, Umka opens every `.umi` library that lies beside a module, those in the current folder for the main program and
  the standard modules included, whether or not a program declares a native function.

Compiling a text runs nothing of it.

### Stopping a program

Umka has no instruction count and no interrupt. `Builder::hook` is called when a function is entered or about to
return and when a fiber is resumed, and can stop the program there. **A loop that calls no function never reaches
it.** To bound the time or memory of any program, run it in a process that you can kill.

## What to know

- A runtime error, `exit()`, an error or panic of a host function, or a stop by the hook ends the interpreter. Later
  calls return `ErrorKind::Terminated`.
- A panic of a host function, a hook or a conversion never unwinds into C. It goes on in the host once Umka has
  returned, with its payload.
- An interpreter is neither `Send` nor `Sync`. Separate interpreters can run on separate threads.
- Runtime errors have a line and no column, because Umka records none.
- Host functions share one namespace: Umka finds them by their bare name.
- A module given as a string is found by the imported path taken from the current folder, not from the folder of the
  importing file.
- A fiber cannot be converted, and host functions called on a fiber other than the main one cannot call back.
- Only a `bool`, a character, a number or a string can be written from Rust into an `any`.
- The path of the current folder and of each module must fit in 254 bytes.
- An infinity can be passed to a program and returned by it. A program that stores one in a variable, or gets one as a
  `real32` from a host function, ends with "Overflow of real" or "Overflow of real32": Umka takes it for a number out of
  range. NaN is not affected.
- What a program prints goes to the C standard output, which is flushed after each call.

## Building

`rumka-sys` compiles Umka with the [`cc`](https://crates.io/crates/cc) crate, so a build needs a C compiler. It needs
no libclang: the bindings are committed, and CI checks that they fit the headers.

`rust-version` is 1.85, and CI has a job that builds with it.

## Platforms

Tested on Linux x86-64 (glibc). CI is set up to build and test Linux arm64, Windows (MSVC) and, in nightly and manual
runs, macOS. Linux with musl and FreeBSD are not covered.

## License

`rumka` is [`BSD-3-Clause`](LICENSES/BSD-3-Clause.txt) OR [`CC0-1.0`](LICENSES/CC0-1.0.txt), at your choice.
`rumka-sys` is `BSD-2-Clause`, as Umka, which it contains: a program built with rUmka has
to carry Umka's notice. See [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md). Patent grant: [PATENTS.md](PATENTS.md).
