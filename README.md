# rsh

A shell with a typed, Rust-like scripting language. A script is checked in full before its first line runs: types, unhandled errors, missing `match` arms, and programs that are not installed.

```rust
#!/usr/bin/env rsh-run

struct Release { name: str, size: int }

fn releases(dir: str) -> Result<List<Release>> {
    let files = ls(dir)?.filter(|f| !f.is_dir && f.size > 1.mb());
    Ok(files.map(|f| Release { name: f.name, size: f.size }))
}

fn main() -> Result<()> {
    let tag = $(git describe --tags)?;
    for release in releases("dist")? {
        print("{release.name}: {release.size} bytes");
        $(rsync dist/{release.name} backup:/releases/{tag}/)?;
    }
    Ok(())
}
```

See [examples/tour.rsh](examples/tour.rsh) for more of the language, or read the documentation with `just docs-open`. Coming from bash or fish? Start with [the cheat sheet](docs/src/cheat-sheet.md).

## How it differs from Rust

- Types are `int`, `float`, `bool`, `str`, `path`, `List<T>`, `Option<T>`, `Result<T>`, `Task<T>`, structs, enums and `fn(T) -> U`.
- No borrowing or lifetimes. Values are copied when changed, so `let b = a;` never lets `b` change `a`.
- `{...}` inside a string is an expression.
- A script can be plain statements, or have a `main`.
- `task::spawn(|| ...)` and `list.par_map(...)` run things at the same time, without `async` or `await`.
- Not there yet: maps, `impl`, generic functions, modules.

## Commands

- `$(program args)` gives a `Result<str>` with the output. As a statement, `$(make)?;` shows the output instead.
- `{x}` is always one argument, whatever it contains. `{..list}` is one argument per item.
- `|`, `<`, `>` and `>>` work. If any program in a pipe fails, the whole command does.
- `*` does not expand: use `{..glob("*.txt")?}`.

## Using it

```sh
rsh-run script.rsh          # check, then run
rsh-run --check script.rsh  # only check
rsh-run -c 'print(1 + 1);'
```

## The interactive shell

`rsh` takes both commands and code, and remembers variables and functions from line to line:

```
~
> let name = "world";
~
> echo hello {name}
hello world
~
> ls *.txt | search notes && echo found
```

- **Completion**: Tab completes programs, files, options with descriptions from man pages, `git` branches, variables and methods. Without man pages, as on Windows, `learn cargo build` reads the options from `cargo build --help`.
- **Finding**: Ctrl+R finds an earlier line, Ctrl+T a file and Alt+C a directory, by typing parts of it. `pick` does the same for any pipe: `cd {$(ls | pick)?}`. Files that git ignores are left out.
- **Editor**: Alt+E opens the line in `$VISUAL` or `$EDITOR`, and brings it back when you close it.
- **Prompt**: the path and the git branch, in your terminal's own colours, and `>` on the next row, which is red after a failure. `RSH_PROMPT` changes it. It never waits for git: in a slow repository, the branch appears at the end of its row a moment later, without moving anything.
- **Suggestions**: earlier lines appear faint and in italics as you type; Right takes them. Lines that start with a space are not kept.
- **`z`**: `cd` remembers where you go, and `z proj api` goes back by parts of the name. `z --list` shows them, and `z -d` forgets one.
- **Built in**, so that no program has to start: `ls`, `cat`, `cp`, `mv`, `rm`, `mkdir`, `touch`, `search`, `replace` and more. `help` lists them.
- **Background**: end a line with `&` and go on working. The next prompt says how it went, `tasks 1` shows its output and `tasks -k 1` stops it.
- `~/.config/rsh/config.rsh` (`%APPDATA%\rsh\config.rsh` on Windows) runs at the start: define functions there.
