# rsh

A shell with a typed, Rust-like scripting language. A script is parsed and type-checked in full before its first line runs. It is not POSIX compatible, on purpose.

Performance is the top priority, then memory use: measure every change.

## Layout

- `crates/core`: the language (parser, type checker, bytecode compiler, virtual machine, built-ins).
- `crates/run`: `rsh-run`, the minimal script runner. Nothing interactive goes in here.
- `crates/shell`: `rsh`, the interactive shell (line editor, completion, `z`, everyday commands).
- `crates/docs`: `rsh-docs`, which writes the reference pages for `docs/`. Not shipped.
- `docs/`: the documentation site, built with mdBook.
- `ROADMAP.md`: what is planned, and how it should work. Remove an item in the commit that does it.
- `bench/`: scripts compared with bash and dash.

## Rules

- The shell never makes the user wait, except for the command they ran. Whatever reads a file, a directory or a program's output for the prompt, Tab or history does so in another thread, as any drive can hang. Nothing moves when it arrives late.
- No unsafe: the workspace forbids `unsafe_code`.
- Few dependencies: each one must earn its place in binary size and memory.
- Built-ins run in-process. Starting a program takes about 200 ms on the target Windows laptop.
- Linux, macOS and Windows are all targets. Keep platform-specific code isolated.
- A mistake that can be found before running is a check error, never a runtime error.
- `$(...)` interpolation is always exactly one argument. Never split or glob it.

## Clean code

- One file, one subject. Think about splitting a file at 400 lines. `just test` refuses more than 600 in `src`: move a subject into its own file, never raise the limit or squeeze the code.
- Say everything once. Look for a helper before writing one, and move code that is needed twice to where both can use it. Lists such as names, options and keys have one home, and the rest reads it.
- One way to do each thing, in the code and in the language. No aliases, and no command that does what another does a little differently.
- Delete what is no longer used. No code that is commented out, no switches for old behaviour, no unfinished parts "for later": those go in `ROADMAP.md`.
- Moving code and changing it are separate commits.

## Commits

Follow the Linux kernel style:

- Subject: `<area>: <what it does>`, such as `shell: complete options from man pages`. The area is a crate or folder (`core`, `run`, `shell`, `bench`, `docs`, `scripts`), `repo` for repository setup and conventions (such as the readme and this file), or `treewide` for changes across the whole tree. Use the imperative, no capital after the colon, no full stop, and at most 75 characters.
- Body: why the change is needed, then what it does, as prose wrapped at 75 columns. Every commit has one.
- One logical change per commit, and every commit builds and passes its tests.
- No `feat:` or `fix:` prefixes. For a fix, add `Fixes: <12-character hash> ("<subject>")` above the other trailers.
- Do not add `Signed-off-by` for anyone: only the person themselves can.

## Language

- `Some(x)` and `Ok(x)` are stored as plain `x`, so the checker rejects `Option<Option<T>>` and `Result<Result<T>>`. See `value.rs`.
- Lists and text are shared until changed. Changing one in place must not leave a second copy in a register, or every `push` copies the list.
- Tasks run in threads with a virtual machine each, and values go between them as copies (`tasks.rs`). Values themselves use `Rc`, so that scripts without tasks pay nothing.
- Only the checker tells `path` and `str` apart. Built-ins that take a path take `str`, which accepts both.
- A command of the shell that also makes sense in a script is short for a function, and both run the same code (`core/src/files.rs`). Scripts can only call the function: see `COMMANDS` in `signatures.rs`.
- Built-in functions are in modules of `std` (`signatures.rs`), and scripts say which they `use`. Only a few basics need none, so that names stay free for the user. The prompt and `config.rsh` have all modules.

## Documentation

- What a built-in does is written in one place: its `///` comment in `core/src/reference/`. The site, `help` and completion all use it, and a test fails if one is missing.
- Shell commands and keys are described in `shell/src/commands.rs`.
- Every `rsh` block and every rsh cell of the cheat sheet is checked by a test. A block followed by an `output` block is also run. Mark one that must be refused with `rsh,refused`.
- A change to the language or the shell changes `docs/` in the same commit.

## Shell

- `line::is_code` decides whether a line is code or a command. A command line is parsed by `core` in its own mode, where `;`, `&&`, `||` and `*` work.
- The prompt is a function in rsh (`shell/src/prompt.rsh`), which `core/src/prompt.rs` runs in a thread. The shell shows what is there after a moment, and never changes the row that the user types on.
- Built-in commands never guess: with an option they do not know, the program of the same name runs instead.
- A built-in must not read the keyboard or a device, as nothing could stop it. See `files::may_block`.
- `foreground` gives a program the terminal. Programs copy the signals that the shell blocks, so it unblocks them while starting one.
- There is no job control. `&` runs a line in another process of the shell (`tasks.rs`), because the current directory belongs to a process.

## Commands

`just test`, `just build`, `just docs` (builds into `target/book/`), `just docs-open` (shows it), `just bench`, `just windows` (builds into `dist/`).

Run Wine without a display, so that it opens no windows on the user's desktop: unset `DISPLAY` and `WAYLAND_DISPLAY`, and set `WINEDLLOVERRIDES="mscoree,mshtml="` to skip its installers.
