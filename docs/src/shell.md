# Using the shell

`rsh` takes both commands and code, and remembers variables and functions from line to line:

```text
~/projects
> let name = "new project";
~/projects
> mkdir {name}
~/projects
> ls *.txt | search notes
```

A line is code if it starts like code, as in `let`, `for` or `name(...)`. Everything else is a command. In a command, `{...}` puts in the value of an expression. It is always one argument, whatever is in it.

There is no `echo`: `print("hello")` works here as in a script, and `<<<` passes text to a program, as in `sort <<< {text}`.

A command that does not exist is often a small mistake, or a habit from another shell. The message then says what to use:

```text
> gti status
error: program `gti` not found
  = help: did you mean `git`?
> export EDITOR=hx
error: program `export` not found
  = help: use `env::set_var("EDITOR", "hx")`
```

This only looks at names that the shell already has in memory, and starts nothing, so the message comes at once.

## Output and errors

| Write | To |
| --- | --- |
| `make > log.txt` | send the output to a file |
| `make 2> log.txt` | send the errors to a file |
| `make &> log.txt` | send both to a file |
| `make \|& search warning` | send both through a pipe, where `\|` only takes the output |

`>>`, `2>>` and `&>>` add to the end of the file. To see nothing of it, send it to `/dev/null`: `make 2>/dev/null` hides the errors. The shell knows this name itself, so it is the same on Windows. A script hides what a program writes with [`.output()`](programs.md), which keeps it instead.

## How long it takes

`time` in front of a command shows how long it took, also for a whole pipe:

```text
> time cargo build --release
    Finished `release` profile [optimized] target(s) in 41.20s
took 41s
```

It writes this to the errors, so the output of the command stays as it is. With an option, as in `time -v make`, the program called `time` runs instead. A script [measures with `Instant::now()`](programs.md#how-long-it-took).

## The prompt

The first row is the current directory and the git branch. You type on the second row. The `>` is red if the last line failed, and `shell::status()` shows the exit status.

At the right end of the first row is the time, in grey. It is when the prompt appeared, and once you press Enter, it is when the line started. If the line took a second or longer, the next prompt says how long:

```text
~/projects/api main                                            12:20
> cargo build --release
    Finished `release` profile [optimized] target(s)

~/projects/api main                                took 20m 5s 12:40
>
```

An empty row follows each line's output. There is none at the top of an empty screen, as when the shell opens.

You can draw it with a function of your own. Put it in your [configuration](#configuration), or try it at the prompt first. This is the usual one:

```rsh
use std::{shell, style};

fn main() {
    shell::set_prompt(|p| {
        p.add(style::bold(style::blue(shell::path())));
        p.slow(|| style::purple(shell::branch().unwrap_or("")));
        p.align_right();
        let took = shell::duration();
        if took.as_secs_f64() >= 1.0 {
            p.add(style::grey("took {took}"));
        }
        p.clock();
        p.new_line();
        let mark = if shell::status() == 0 { style::blue(">") } else { style::red(">") };
        p.add(style::bold(mark));
    });
    shell::set_footer(|p| p.new_line());
}
```

- `p.add(text)` shows text at once.
- `p.slow(|| ...)` is for what takes time, such as reading a file or running a program. It runs in the background, and is filled in when it is there.
- `p.new_line()` goes on in a new row. You type on the last one.
- `p.align_right()` puts the rest of the row at its right end. If the terminal is too narrow for both sides, only the left one is there.
- `p.clock()` is the time, as above.

`shell::set_footer` is for what comes after the output of a line, before the next prompt. It works the same way, and the usual one is only an empty row.

There is a space between parts, and an empty one is left out. [`style`](functions.md#style-red) has the colours and bold text, and [`shell`](functions.md#shell-status) knows the path, the branch, the status and how long the last line took. You can use everything else too:

```rsh
fn cluster() -> str {
    match cmd!("kubectl config current-context").output() {
        Ok(output) => style::cyan(output.stdout.trim_end()),
        Err(_) => "",
    }
}

shell::set_prompt(|p| {
    p.add(shell::path());
    p.slow(cluster);
    p.new_line();
    p.add("$");
});
```

The prompt never makes you wait, whatever the function does. If the whole function takes too long, you get a plain `>`, and the rows above are filled in later. The row you type on never changes, so what you type never moves. If the function fails, you get the usual prompt and a message.

## The terminal

The title of the window or tab is the current directory, and the line while one is running. The terminal also learns the directory, so a new tab or split opens in the same one. This works in Windows Terminal, and in most others.

## Completion

Tab completes programs, files, options, `git` branches, variables and methods. If nothing starts with what you typed or has it inside, its letters are enough: `cat nts` finds `notes.txt`. The commands and options of a script in rsh, on `PATH` or in `run.rsh`, come from the script itself. For other programs, options and what they do come from man pages. Where there are none, as on Windows, `learn cargo build` reads them from `cargo build --help`.

Earlier lines appear faint and in italics while you type, and Right takes them. Lines that start with a space are not kept in the history.

## Colours

The name of a command is green, and red if there is no such command. While it could still become one, it has no colour. Text in quotes, values in `{...}` and signs such as `|` have colours of their own, and so do the parts of code.

These are the colours of your terminal's theme. Set the variable `NO_COLOR` before the shell starts to have none.

## Finding things

Type parts of what you are looking for, in order: `smrs` finds `src/main.rs`.

- Ctrl+R finds an earlier line.
- Ctrl+T finds a file below the current directory, and adds it to the line. Files that git ignores are left out.
- Alt+C finds a directory, and goes there.
- `pick` lets you choose a line of any output:

```text
> history | pick
```

To go on with what was chosen, use [`io::choose`](functions.md#io-choose):

```rsh
/// Go to one of the projects
pub fn project() -> Result<()> {
    match io::choose("Project", fs::glob("projects/*")?)? {
        Some(dir) => env::set_current_dir(dir),
        None => Ok(()),
    }
}
```

Several words must all match. `'word` matches exactly, `^word` at the start, `word$` at the end, and `!word` leaves out what matches.

## Going places

`cd` remembers where you have been, and `z` goes back by parts of the name: `z proj api`. `z` with the path of a directory goes there and remembers it too, and `z .` remembers the one you are in.

The shortest path that matches wins, and the alphabet decides between equally long ones. How often you go somewhere does not matter, so the same words lead to the same place until you add or forget a directory.

`z --list` shows the directories it knows, in the order that `z` tries them. `z -d` opens the finder to choose one to forget, and `z -d old` starts with those that match `old`.

`history` shows earlier lines, and `history -l` shows each time one was run, with when and where: `history -l | search cargo`.

Directories are kept in `dirs.txt`, and earlier lines in `history.txt`. Several shells can use them at once. Both are plain text, in `~/.local/share/rsh`, or in `%LOCALAPPDATA%\rsh` on Windows.

Each of the shell's own commands explains itself with `--help`, and `help` lists them all.

## The commands of a project

`run build` runs the function `build` in the project's file `run.rsh`, and `run` lists what is there. See [A script's own commands](arguments.md).

## Longer lines

Enter starts a new row while a block is still open, and Alt+Enter always does. Alt+E opens the line in `$VISUAL` or `$EDITOR`. When you close the editor, the text is back on the line, and does not run until you press Enter.

## Running in the background

End a line with `&`, and go on working. See [Async and background work](async.md).

## Your own commands

A `pub fn` is a command at the prompt, as it is [in a script](arguments.md): its parameters are the arguments, Tab completes them, and `--help` shows its comment.

```rsh
/// Create a directory and go there
pub fn mkcd(dir: path) -> Result<()> {
    fs::create_dir_all(dir)?;
    env::set_current_dir(dir)
}
```

```text
> mkcd projects/new
```

It comes before a program or a command of the shell with the same name.

To turn off a command of the shell, use `shell::disable`. With `z` off, the shell also stops remembering directories, which leaves that to a program such as zoxide:

```rsh
use std::{env, shell};

fn main() {
    shell::disable("z");
}

/// Go to a directory that zoxide knows, by parts of its path
pub fn z(words: List<str>) -> Result<()> {
    let dir = if words.len() == 1 && path(words[0]).is_dir() {
        words[0]
    } else {
        cmd!("zoxide query -- {..words}").output()?.exit_ok()?.stdout.trim_end()
    };
    env::set_current_dir(dir)?;
    cmd!("zoxide add -- {env::current_dir()?}").status()?.exit_ok()
}
```

## Configuration

`~/.config/rsh/config.rsh`, or `%APPDATA%\rsh\config.rsh` on Windows, is read when the shell starts. It looks like any other script: `main` runs then, each `pub fn` is a command, and the prompt can call all functions.

```rsh
use std::env;

fn main() {
    env::set_var("EDITOR", "hx");
}

/// What has changed
pub fn gs() -> Result<()> {
    cmd!("git status --short --branch").status()?.exit_ok()
}
```
