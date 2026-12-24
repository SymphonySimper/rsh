# Introduction

rsh is a shell for Linux, macOS and Windows. Its language looks like Rust, and a script is checked in full before its first line runs: types, errors that nobody handles, missing cases in a `match`, and programs that are not installed.

```rsh
use std::fs;

struct Release { name: str, size: int }

fn releases(dir: str) -> Result<List<Release>> {
    let files = fs::ls(dir)?.filter(|f| !f.is_dir && f.size > 1.mb());
    Ok(files.map(|f| Release { name: f.name, size: f.size }))
}

fn main() -> Result<()> {
    for release in releases("dist")? {
        print("{release.name}: {release.size} bytes");
        cmd!("rsync dist/{release.name} backup:/releases/").status()?.exit_ok()?;
    }
    Ok(())
}
```

There are two programs:

- `rsh` is the interactive shell. It has completion, a fuzzy finder, and its own everyday commands.
- `rsh-run` only runs scripts. It is small and starts in less than a millisecond.

```sh
rsh-run script.rsh          # check, then run
rsh-run --check script.rsh  # only check
rsh-run -c 'print(1 + 1);'
```

rsh is not compatible with POSIX, on purpose. If you know bash or fish, start with [the cheat sheet](cheat-sheet.md).
