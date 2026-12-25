# rsh

A shell with a typed, Rust-like scripting language. A script is checked in full before its first line runs: types, unhandled errors, missing `match` arms, and programs that are not installed.

```rust
use std::fs;

struct Release { name: str, size: int }

fn releases(dir: str) -> Result<List<Release>> {
    let files = fs::ls(dir)?.filter(|f| !f.is_dir && f.size > 1.mb());
    Ok(files.map(|f| Release { name: f.name, size: f.size }))
}

fn main() -> Result<()> {
    let tag = cmd!("git describe --tags").output()?.exit_ok()?.stdout.trim_end();
    for release in releases("dist")? {
        print("{release.name}: {release.size} bytes");
        cmd!("rsync dist/{release.name} backup:/releases/{tag}/").status()?.exit_ok()?;
    }
    Ok(())
}
```

See [examples/tour.rsh](examples/tour.rsh) for more of the language, and the other [examples](examples) for scripts that do something: [commands for NixOS](examples/nixos.rsh), [converting videos](examples/vidconv.rsh), [text from images](examples/ocr.rsh) and [sessions of tmux](examples/tmux-project.rsh). Or read the documentation with `just docs-open`. Coming from bash or fish? Start with [the cheat sheet](docs/src/cheat-sheet.md).

## How it differs from Rust

- Types are `int`, `float`, `bool`, `str`, `path`, `List<T>`, `HashMap<K, V>`, `HashSet<T>`, `Option<T>`, `Result<T>`, `Task<T>`, structs, enums and `fn(T) -> U`.
- No borrowing or lifetimes. Values are copied when changed, so `let b = a;` never lets `b` change `a`.
- `{...}` inside a string is an expression.
- `main` can take arguments, and each `pub fn` is a command of the script.
- `#[cfg(target_os = "windows")]` says which system a function is for, and those for other systems are checked too.
- `task::spawn(|| ...)` and `list.par_map(...)` run things at the same time, without `async` or `await`.
- There are no generic functions, to keep it small. `impl` is not there yet.

## Commands

- Functions with a name from Rust's `std` do the same as there, with two exceptions: `env::args()` leaves out the name of the script, and `fs::rename` also works between disks. Others have a name that Rust does not use.
- `cmd!("program args")` is a `Command`, and runs with `.status()?` or `.output()?`, as in Rust. `.exit_ok()?` stops the script if the program fails, and a status that nobody looks at is refused.
- `{x}` is always one argument, whatever it contains. `{..list}` is one argument per item.
- `.pipe(command)`, `.input(text)`, `.write(file)` and `.append(file)` connect it. If any program in a pipe fails, the whole command does.
- `*` does not expand: use `{..fs::glob("*.txt")?}`.

## Installing

With [Nix](https://nixos.org), on Linux and macOS:

```sh
nix run github:SymphonySimper/rsh          # try the shell
nix profile add github:SymphonySimper/rsh  # install `rsh` and `rsh-run`
```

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
> let name = "new project";
~
> mkdir {name}
~
> ls *.txt | search notes
```

- **Completion**: Tab completes programs, files, options with descriptions from man pages, `git` branches, variables and methods. Without man pages, as on Windows, `learn cargo build` reads the options from `cargo build --help`.
- **Finding**: Ctrl+R finds an earlier line, Ctrl+T a file and Alt+C a directory, by typing parts of it. `pick` does the same for any pipe: `history | pick`. Files that git ignores are left out.
- **Editor**: Alt+E opens the line in `$VISUAL` or `$EDITOR`, and brings it back when you close it.
- **Colours while typing**: the name of a command is red if there is no such command, before you press Enter.
- **Errors**: `make 2>/dev/null` hides them, `make |& search warning` looks through them, also on Windows. `time make` shows how long it took.
- **Prompt**: the path and the git branch, in your terminal's own colours, and `>` on the next row, which is red after a failure. At the right are the time, and how long the last command took. You can draw it with a function of your own. It never waits for git: in a slow repository, the branch appears at the end of its row a moment later, without moving anything.
- **Suggestions**: earlier lines appear faint and in italics as you type; Right takes them. Lines that start with a space are not kept.
- **`z`**: `cd` remembers where you go, and `z proj api` goes back by parts of the name. `z --list` shows them, and `z -d` forgets one.
- **Built in**, so that no program has to start: `ls`, `cat`, `cp`, `mv`, `rm`, `mkdir`, `touch`, `search`, `replace` and more. `help` lists them.
- **Background**: end a line with `&` and go on working. The next prompt says how it went, `tasks 1` shows its output and `tasks -k 1` stops it.
- `~/.config/rsh/config.rsh` (`%APPDATA%\rsh\config.rsh` on Windows) runs at the start: define functions there.

## License

[MIT](LICENSE)
