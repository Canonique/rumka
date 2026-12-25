<!-- SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co> -->
<!-- SPDX-License-Identifier: BSD-3-Clause OR CC0-1.0 -->

# Changelog

The two crates have their own versions; each entry names the crate it is about. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the versions follow
[Semantic Versioning](https://semver.org/).

## 2026-12-25

### Added

- `rumka` 0.1.0: compiling and running Umka programs, modules from strings, Rust functions and closures given to a
  program, typed calls into it, values converted both ways, warnings, call stacks, errors with positions, a hook that
  can stop a program, and the switches of Umka's file system access and native modules.
- `rumka-sys` 0.1.0+umka.2.0.0: Umka 2.0 built from source, with a shim that contains Umka's `longjmp`s and bindings
  of both.
