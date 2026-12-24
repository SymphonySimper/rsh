# Roadmap

What is planned, in order. Nothing here is built yet, and the examples show the idea, not a final form.

## Goal

Every file looks the same: `run.rsh`, `config.rsh` and scripts. It looks like Rust, and what has a name from Rust does the same as in Rust. What Rust does not have gets a name that Rust does not use, so that nothing looks familiar and behaves differently.

```rsh
use std::{io, os};

mod helpers;

/// Runs when no command is given
fn main() -> Result<()> {
    build_system(None)
}

/// Rebuild the system
#[cfg(target_os = "linux")]
pub fn build_system(host: Option<str>) -> Result<()> {
    let host = host.unwrap_or(os::hostname());
    cmd!("sudo nixos-rebuild switch --flake .#{host}").run()
}

/// Push the current branch
pub fn push() -> Result<()> {
    let branch = cmd!("git branch --show-current").read()?;
    if io::confirm("Push {branch}?")? {
        cmd!("git push origin {branch}").run()?;
    }
    Ok(())
}
```

## 1. `Command` instead of `$(...)`

`cmd!("...")` is a value of the type `Command`: one program and its arguments. Nothing runs until a method says so.

| Method | What it does | In Rust |
| --- | --- | --- |
| `.status()?` | runs it and shows the output, gives an `ExitStatus` with `.success()` and `.code()` | the same |
| `.output()?` | runs it, gives an `Output` with `status`, `stdout` and `stderr` | the same, but the output is text |
| `.env(name, value)` | sets a variable for this command only | the same |
| `.current_dir(path)` | runs it in another directory | the same |
| `.run()?` | like `.status()`, but fails if the program does | not there |
| `.read()?` | gives what it wrote, without the last line break, and fails if the program does | not there |
| `.pipe(command)` | sends its output to another command | not there |
| `.input(text)` | gives it text to read | not there |
| `.write(file)`, `.append(file)` | sends its output to a file | not there |

In Rust, `.status()?` and `.output()?` only fail if the program cannot start. A script nearly always wants to stop when a program fails, so most use `.run()` and `.read()`. The other two are for programs whose status is an answer:

```rsh
if cmd!("grep -q TODO {file}").status()?.success() {
    print("{file} has open tasks");
}
```

- `{x}` is always one argument, and `{..list}` is one for each item. Text in single quotes stays as it is, so `'{{json .}}'` works.
- In a pipe, any program that fails counts, except one that stops because the next has read enough.
- These are mistakes that the check finds: a command that never runs, an `ExitStatus` that nobody looks at, `cmd!` with anything but text written in place, and `|`, `<`, `>`, `&&` or `*` without quotes. Each says what to write instead.
- At the prompt, `git log | wc -l` stays, as the short form of the same `Command`s. `$(...)` goes away there too: `cd {cmd!("git rev-parse --show-toplevel").read()?}`.

Open: on Windows, a program may report a failure when the next one stops reading. There is no signal that tells it apart from a real one.

## 2. The same shape for every file

- Code is only in functions. Only a line at the prompt stands alone.
- `main` runs when no command is given. In `config.rsh`, that is when the shell starts. Without `main`, the commands are listed.
- `main` and commands can be in one file, and `main` then has no parameters.
- Every file says what it uses with `use`, also `config.rsh`.
- Default values for parameters go away. An `Option` can be left out, and the function decides what that means. The `///` comment says so, as the help cannot know.
- Commands of `run.rsh` run in its directory, and `env::caller_dir()` is where the user is. Every other script runs where the user is, also one with commands. The directory is set once, for the command that was typed: `run web dev` starts in `web/`, but calling `web::dev()` changes nothing. A `path` argument starts where the user is.

## 3. Code for all systems is checked on all systems

`#[cfg(target_os = "windows")]` before a function, with `not(...)` and `any(...)`, as in Rust. The names are those of `os::name()`. There is no `unix`, as that is a second way to say the same.

Unlike in Rust, functions for other systems are checked too, in every script. A mistake in one for Windows shows on Linux. Calling a function that does not exist on every system where the caller does is a mistake as well.

Only the programs for this system have to be installed. A command for another system is not listed.

## 4. `mod` and `static`

- `mod web;` reads `web.rsh`, or `web/run.rsh`. Its `pub` functions are called as `web::dev()`.
- The commands of a script are the `pub fn`s of the file that is started. With `pub mod web;`, those of `web` are there as `run web dev`. A plain `mod` adds none, so helpers stay hidden.
- `static COMMIT: str = cmd!("git rev-parse HEAD").read()?;` is there for all functions of the file. It runs when it is first used, so that help and Tab never wait for it. If it fails, the script stops with that error.

## 5. Names from Rust

| Now | Then |
| --- | --- |
| `fs::read` | `fs::read_to_string` |
| `fs::mkdir` | `fs::create_dir_all` |
| `fs::rm`, `fs::rm_all` | `fs::remove_file`, `fs::remove_dir_all` |
| `fs::cp`, `fs::mv` | `fs::copy`, `fs::rename` |
| `fs::cwd`, `fs::cd` | `env::current_dir`, `env::set_current_dir` |
| `env::get`, `env::set` | `env::var`, which gives a `Result`, and `env::set_var` |
| `name`, `stem` and `resolve` of a `path` | `file_name`, `file_stem` and `canonicalize` |

`ls`, `cp`, `cd` and the others stay as commands at the prompt. What Rust does not have, or does differently, keeps its own name: `fs::glob` and `fs::append`, but also `fs::ls`, which gives a list, and `env::home`, which is never missing.

## 6. The system, and questions

- `os::name()`, `os::distro()` (an `Option`), `os::version()`, `os::hostname()`, `os::user()`, `env::config_dir()` and `env::rsh_version()`. They read files or ask the system, and start no program.
- `io::confirm(question)`, `io::input(question)` and `io::choose(question, list)`. Without a keyboard they fail, and never guess an answer.

## 7. Tab for scripts

Tab completes the commands and options of every rsh script on `PATH`, not only those of `run.rsh`.

## Tried on real scripts

A `justfile`:

```rsh
use std::os;

/// Rebuild the system, by default for this computer
#[cfg(target_os = "linux")]
pub fn build_system(host: Option<str>) -> Result<()> {
    let host = host.unwrap_or(os::hostname());
    cmd!("sudo nixos-rebuild switch --flake .#{host}").run()
}

/// Delete old generations, of the system and of this user
#[cfg(target_os = "linux")]
pub fn clean() -> Result<()> {
    cmd!("sudo nix-collect-garbage -d").run()?;
    cmd!("nix-collect-garbage -d").run()
}

/// Format the code
#[cfg(not(target_os = "windows"))]
pub fn fmt(args: List<str>) -> Result<()> {
    cmd!("nix fmt {..args}").run()
}

#[cfg(target_os = "linux")]
pub fn gnome_nested_shell() -> Result<()> {
    cmd!("dbus-run-session gnome-shell --devkit --wayland").env("SHELL_DEBUG", "all").run()
}
```

A script with commands, `vidconv shrink a.mp4`:

```rsh
#!/usr/bin/env rsh-run

/// Make a video smaller
pub fn shrink(file: path) -> Result<()> {
    let out = file.with_extension("small.mp4");
    cmd!("ffmpeg -i {file} -vcodec libx265 -crf 28 {out}").run()
}

/// Turn a video into a GIF, 720 wide by default
pub fn to_gif(file: path, width: Option<int>) -> Result<()> {
    let width = width.unwrap_or(720);
    let filter = "fps=10,scale={width}:-1:flags=lanczos,split[s0][s1];[s0]palettegen[p];[s1][p]paletteuse";
    let out = file.with_extension("gif");
    cmd!("ffmpeg -i {file} -vf {filter} -loop 0 {out}").run()
}
```

A script that does one thing, `ocr --lang deu`:

```rsh
#!/usr/bin/env rsh-run

/// Read the text in an image, by default from the clipboard and in English
fn main(image: Option<path>, lang: Option<str>) -> Result<()> {
    let lang = lang.unwrap_or("eng");
    match image {
        Some(image) => cmd!("tesseract {image} - -l {lang}").run(),
        None => cmd!("wl-paste").pipe(cmd!("tesseract stdin - -l {lang}")).run(),
    }
}
```

One with a choice, for tmux:

```rsh
#!/usr/bin/env rsh-run

use std::{env, fs, io};

/// Go to the session of a project, or start one
fn main() -> Result<()> {
    let root = env::home() / "Projects";
    let mut names = [];
    for dir in fs::glob("{root}/*/*")? {
        if dir.is_dir() {
            names.push(dir.relative_to(root)?.to_str());
        }
    }
    match io::choose("Project", names)? {
        Some(name) => open(name, root / name),
        None => Ok(()),
    }
}

fn open(name: str, dir: path) -> Result<()> {
    // Without the `=`, tmux also takes a name that only starts like this.
    if !cmd!("tmux has-session -t ={name}").status()?.success() {
        cmd!("tmux new-session -d -s {name} -c {dir}").run()?;
    }
    cmd!("tmux switch-client -t {name}:").run()
}
```
