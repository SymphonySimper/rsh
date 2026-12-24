# A script's own commands

Each `pub fn` in a script is a command that can be started from outside. Its parameters are the arguments, and the `///` comment before it is the help:

```rsh
use std::fs;

enum Target { Linux, Windows }

/// Build everything, by default for Linux
pub fn build(target: Option<Target>, jobs: Option<int>, release: bool) {
    let target = target.unwrap_or(Target::Linux);
    print("building for {target} with {jobs.unwrap_or(4)} jobs");
}

/// Run the tests, after a build
pub fn test(names: List<str>) {
    build(None, None, false);
    print("testing {names}");
}
```

One command needs another by calling it, as `test` does. Started with `rsh-run`:

```text
> rsh-run project.rsh
  build [target] [jobs] [--release]  Build everything, by default for Linux
  test [names...]                    Run the tests, after a build
> rsh-run project.rsh build windows --release
building for Windows with 4 jobs
> rsh-run project.rsh build --relase
error: unknown option `--relase`: did you mean `--release`?
usage: rsh-run project.rsh build [target] [jobs] [--release]
```

Arguments are checked before anything runs, and so are the programs that this command needs. `--help` after a command describes it.

| Parameter | On the command line |
| --- | --- |
| `target: str` | must be there |
| `jobs: Option<int>` | can be left out, and is `None` then |
| `release: bool` | `--release` |
| `names: List<str>` | takes the rest, which may be nothing |

- An argument can be a `bool`, `str`, `path`, `int`, `float`, or an enum without fields.
- Each can also be given by name, as in `--jobs 2` or `--jobs=2`. This is the way to skip one that comes before it.
- What happens without an argument is up to the function, usually with `unwrap_or`. Say so in its comment, as the help cannot know.
- After `--`, nothing is an option.
- `dry_run` is typed as `--dry-run`, and `Target::MacOs` as `mac-os`.

## The commands of a project

Put the commands that you need for a project in `run.rsh`, at the top of it. The shell's `run` finds it from any directory below:

```text
~/projects/api/src> run
  build [target] [jobs] [--release]  Build everything, by default for Linux
  test [names...]                    Run the tests, after a build
~/projects/api/src> run build windows
building for Windows with 4 jobs
```

`run` always loads the file with this name, and nothing else uses it. The commands run in its directory, wherever you are. An argument that is a `path` still starts where you are, and `env::caller_dir()?` is that directory. Any other script runs where you are.

Tab completes commands, options and the values of an enum, as it does for [any script](#scripts-by-name). It reads the script itself for that, so there is nothing to install or to keep up to date.

Where there is no rsh, as in CI, `rsh-run run.rsh build` does the same.

## In several files

A project with several parts can give each its own file. With `pub mod`, the commands of a [module](modules.md#in-other-files) are there after its name:

```text
run.rsh             pub mod web;
web/main.rsh        pub fn dev(), pub fn build(), fn main()
```
```text
~/projects/shop> run web dev
```

They run in `web/`, the directory of their file. `run web` runs its `main`, or lists its commands if it has none. Only the command that you type changes the directory: a function that calls `web::dev()` stays where it is.

`run` uses the nearest `run.rsh`. So `web/` can also have one of its own, for a project that is not part of this one.

`pub(crate) fn` is for other modules of the script only, and not a command. Without `pub`, a `mod` adds no commands.

## One command only

A script that does one thing takes its arguments in `main` in the same way:

```rsh
use std::fs;

/// Count the lines of a file
fn main(file: path, empty: bool) -> Result<()> {
    let lines = fs::read_to_string(file)?.lines();
    print(lines.filter(|line| empty || line != "").len());
    Ok(())
}
```

A script can have both: `main` then runs when no command is given, and has no parameters.

Without commands, a `main` without parameters gets all arguments as text from `env::args()`.

## Scripts by name

A file whose name ends with `.rsh` is a script in rsh. In a directory on `PATH`, its name alone starts it, from the shell and from other scripts:

```text
~/bin/vidconv.rsh
~/videos> vidconv shrink holiday.mp4
```

It needs no first line with `#!`, and no permission to run. So this works in the same way on Windows, and the shell runs the script itself instead of starting another program. A program with the same name comes first.

Only others, such as bash or systemd, cannot start it like that. Give them `rsh-run ~/bin/vidconv.rsh`. Or, on Linux and macOS, begin the script with `#!/usr/bin/env rsh-run`, and `chmod +x` it.

## Asking

What a script does not get as an argument, it can ask for:

```rsh
use std::io;

/// Delete a branch
fn main(branch: Option<str>) -> Result<()> {
    let known = cmd!("git branch --format=%(refname:short)").output()?.exit_ok()?.stdout.lines();
    let branch = match branch {
        Some(branch) => branch,
        None => io::choose("Branch", known)?.ok_or("no branch was chosen")?,
    };
    if io::confirm("Delete {branch}?")? {
        cmd!("git branch -D {branch}").status()?.exit_ok()?;
    }
    Ok(())
}
```

`io::input("Name:")?` asks for text. In the shell, `io::choose` is the finder. An answer is never guessed: without a keyboard, as in CI or a task, a question fails.
