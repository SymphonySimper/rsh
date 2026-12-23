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

See [examples/tour.rsh](examples/tour.rsh) for more of the language.

## How it differs from Rust

- Types are `int`, `float`, `bool`, `str`, `List<T>`, `Option<T>`, `Result<T>`, structs, enums and `fn(T) -> U`.
- No borrowing or lifetimes. Values are copied when changed, so `let b = a;` never lets `b` change `a`.
- `{...}` inside a string is an expression.
- A script can be plain statements, or have a `main`.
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

`rsh-jobs` is a prototype of Ctrl+Z, `jobs` and `fg` that also works on Windows. Programs keep running in the background; they are not paused.
