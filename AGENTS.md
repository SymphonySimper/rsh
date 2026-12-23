# rsh

A shell with a typed, Rust-like scripting language. A script is parsed and type-checked in full before its first line runs. It is not POSIX compatible, on purpose.

Performance is the top priority, then memory use: measure every change.

## Layout

- `crates/core`: the language (parser, type checker, bytecode compiler, virtual machine, built-ins).
- `crates/run`: `rsh-run`, the minimal script runner. Nothing interactive goes in here.
- The interactive shell (prompt, completion, `z`) will be its own crate on top of `core`.

## Rules

- No unsafe: the workspace forbids `unsafe_code`.
- Few dependencies: each one must earn its place in binary size and memory.
- Built-ins run in-process. Starting a program takes about 200 ms on the target Windows laptop.
- Linux, macOS and Windows are all targets. Keep platform-specific code isolated.
- A mistake that can be found before running is a check error, never a runtime error.
- `$(...)` interpolation is always exactly one argument. Never split or glob it.
