# rsh

A shell with a typed, Rust-like scripting language. A script is parsed and type-checked in full before its first line runs. It is not POSIX compatible, on purpose.

Performance is the top priority, then memory use: measure every change.

## Layout

- `crates/core`: the language (parser, type checker, bytecode compiler, virtual machine, built-ins).
- `crates/run`: `rsh-run`, the minimal script runner. Nothing interactive goes in here.
- `crates/shell`: `rsh`, the interactive shell (line editor, completion, `z`, everyday commands).
- `crates/docs`: `rsh-docs`, which writes the reference pages for `docs/`. Not shipped.
- `crates/dev`: `rsh-dev`, the tools for working on this: checks, git hooks, cargo for Windows, benchmarks. Not shipped.
- `docs/`: the documentation site, built with mdBook.
- `ROADMAP.md`: what is planned, and how it should work.
- `bench/`: scripts compared with bash and dash.
- `flake.nix`: the package for Nix.
- `.agents/skills/`: instructions for agents, such as `maintain` for cleaning up.

## Checks

`just test` checks what a tool can check, and git runs it for each commit before a push. Run it once in a new clone, as that also turns on the git hooks. Never go around a check: no `--no-verify`, and no weaker lint, larger limit or longer list to get something through without asking the user. Clippy's lints are in `Cargo.toml` and `clippy.toml`, the other rules in `crates/dev/tests/rules.rs`, and those for commit messages in `crates/dev/src/commits.rs`. Each says what to do when it fails.

A new rule belongs here only if no check can enforce it.

## Rules

What no tool can check:

- The shell never makes the user wait, except for the command they ran. Whatever reads a file, a directory or a program's output for the prompt, Tab or history does so in another thread, as any drive can hang. Nothing moves when it arrives late. Clippy asks for a reason at each call that could: it must be true.
- A mistake that can be found before running is a check error, never a runtime error.
- `{x}` in a command is always exactly one argument. Never split or glob it.
- One file, one subject. Think about splitting a file at 400 lines. To get below the limit, move a subject out, and never squeeze the code.
- Say everything once. Look for a helper before writing one. Lists such as names, options and keys have one home, and the rest reads it.
- One way to do each thing, in the code and in the language. No command that does what another does a little differently, and no switches for old behaviour.

## Commits

Linux kernel style, such as `shell: complete options from man pages`. A hook checks the form. What it cannot check:

- The subject is in the imperative. The body says why the change is needed, then what it does, as prose.
- One logical change per commit. Moving code and changing it are separate commits.
- A fix names the commit that broke it in a line with `Fixes:`.
- Work from `ROADMAP.md` is removed there in the commit that does it.

## Language

- `Some(x)` and `Ok(x)` are stored as plain `x`, so the checker rejects `Option<Option<T>>` and `Result<Result<T>>`. See `value.rs`.
- Lists and text are shared until changed. Changing one in place must not leave a second copy in a register, or every `push` copies the list.
- Tasks run in threads with a virtual machine each, and values go between them as copies (`tasks.rs`). Values themselves use `Rc`, so that scripts without tasks pay nothing.
- Only the checker tells `path` and `str` apart. Built-ins that take a path take `str`, which accepts both.
- A command of the shell that also makes sense in a script is short for a function, and both run the same code (`core/src/files.rs`). Scripts can only call the function: see `COMMANDS` in `signatures/mod.rs`.
- Built-in functions are in modules of `std` (`signatures/mod.rs`), and scripts say which they `use`. Only a few basics need none, so that names stay free for the user. The prompt and `config.rsh` have all modules.

## Documentation

- What a built-in does is written in one place: its `///` comment in `core/src/reference/`. The site, `help` and completion all use it.
- Shell commands and keys are described in `shell/src/commands.rs`.
- Every `rsh` block and every rsh cell of the cheat sheet is checked by a test. A block followed by an `output` block is also run. Mark one that must be refused with `rsh,refused`.
- A change to the language or the shell changes `docs/` in the same commit.

## Shell

- `line::is_code` decides whether a line is code or a command. A command line is parsed by `core` in its own mode, where `;`, `&&`, `||` and `*` work.
- The prompt is a function in rsh (`shell/src/prompt.rsh`), which `core/src/prompt.rs` runs in a thread. The shell shows what is there after a moment, and never changes the row that the user types on.
- Built-in commands never guess: with an option they do not know, the program of the same name runs instead.
- A built-in must not read a device, as nothing could stop it. See `files::may_block`.
- `foreground` gives a program the terminal. Programs copy the signals that the shell blocks, so it unblocks them while starting one.
- There is no job control. `&` runs a line in another process of the shell (`tasks.rs`), because the current directory belongs to a process.

## Commands

`just test`, `just test-windows` (Clippy and tests for Windows, in Wine), `just build`, `just docs` (builds into `target/book/`), `just docs-open` (shows it), `just bench`, `just windows` (builds into `dist/`).
