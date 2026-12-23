# rsh

A shell with a typed, Rust-like scripting language. A script is parsed and type-checked in full before its first line runs. It is not POSIX compatible, on purpose.

Performance is the top priority, then memory use: measure every change.

## Layout

- `crates/core`: the language (parser, type checker, bytecode compiler, virtual machine, built-ins).
- `crates/run`: `rsh-run`, the minimal script runner. Nothing interactive goes in here.
- `crates/jobs`: `rsh-jobs`, a prototype of Ctrl+Z on Windows. Each program gets its own pseudo-console, and the shell chooses which one is shown and typed into.
- `bench/`: scripts compared with bash and dash.
- The interactive shell (prompt, completion, `z`) will be its own crate on top of `core`.

## Rules

- No unsafe: the workspace forbids `unsafe_code`.
- Few dependencies: each one must earn its place in binary size and memory.
- Built-ins run in-process. Starting a program takes about 200 ms on the target Windows laptop.
- Linux, macOS and Windows are all targets. Keep platform-specific code isolated.
- A mistake that can be found before running is a check error, never a runtime error.
- `$(...)` interpolation is always exactly one argument. Never split or glob it.

## Language

- `Some(x)` and `Ok(x)` are stored as plain `x`, so the checker rejects `Option<Option<T>>` and `Result<Result<T>>`. See `value.rs`.
- Lists and text are shared until changed. Changing one in place must not leave a second copy in a register, or every `push` copies the list.

## Commands

`just test`, `just build`, `just bench`.

Wine cannot run `rsh-jobs` as it is: its console does not know `--inheritcursor`, which `portable-pty` always asks for.
