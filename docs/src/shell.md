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

## The prompt

The first row is the current directory and the git branch. You type on the second row. The `>` is red if the last line failed, and `status` shows the exit status.

The prompt never waits for git. In a slow repository, the branch appears at the end of its row a moment later, and nothing else moves. Colours are those of your terminal, so the prompt fits its theme.

To change it, set `RSH_PROMPT` in the [configuration](#configuration). This is the usual one:

```rsh
env::set("RSH_PROMPT", "path branch newline >");
```

| Word | Shows |
| --- | --- |
| `path` | the current directory |
| `branch` | the git branch |
| `status` | the exit status, if the last line failed |
| `user` | your name |
| `newline` | what follows is on the row you type on |

Anything else is shown as it is. Add a colour after a colon: `path:green`. There are `red`, `green`, `yellow`, `blue`, `purple`, `cyan`, `grey` and `plain`. Leave out `branch` for a prompt without it, or `newline` for a prompt on one row, as in `"path $"`. On one row, a branch that takes long to find is left out, as it would push what you type away.

## Completion

Tab completes programs, files, options, `git` branches, variables and methods. Options and what they do come from man pages. Where there are none, as on Windows, `learn cargo build` reads them from `cargo build --help`.

Earlier lines appear faint and in italics while you type, and Right takes them. Lines that start with a space are not kept in the history.

## Finding things

Type parts of what you are looking for, in order: `smrs` finds `src/main.rs`.

- Ctrl+R finds an earlier line.
- Ctrl+T finds a file below the current directory, and adds it to the line. Files that git ignores are left out.
- Alt+C finds a directory, and goes there.
- `pick` lets you choose a line of any output:

```text
> cd {$(ls | pick)?}
```

Several words must all match. `'word` matches exactly, `^word` at the start, `word$` at the end, and `!word` leaves out what matches.

## Going places

`cd` remembers where you have been, and `z` goes back by parts of the name: `z proj api`. `z` with the path of a directory goes there and remembers it too, and `z .` remembers the one you are in.

The shortest path that matches wins, and the alphabet decides between equally long ones. How often you go somewhere does not matter, so the same words lead to the same place until you add or forget a directory.

`z --list` shows the directories it knows, in the order that `z` tries them. `z -d` opens the finder to choose one to forget, and `z -d old` starts with those that match `old`.

`history` shows earlier lines, and `history -l` shows each time one was run, with when and where: `history -l | search cargo`.

Directories are kept in `dirs.txt`, and earlier lines in `history.txt`. Several shells can use them at once. Both are plain text, in `~/.local/share/rsh`, or in `%LOCALAPPDATA%\rsh` on Windows.

Each of the shell's own commands explains itself with `--help`, and `help` lists them all.

## Longer lines

Enter starts a new row while a block is still open, and Alt+Enter always does. Alt+E opens the line in `$VISUAL` or `$EDITOR`. When you close the editor, the text is back on the line, and does not run until you press Enter.

## Running in the background

End a line with `&`, and go on working. See [Async and background work](async.md).

## Configuration

`~/.config/rsh/config.rsh`, or `%APPDATA%\rsh\config.rsh` on Windows, runs when the shell starts. It is a normal script: define functions in it, or set variables for programs.

```rsh
env::set("EDITOR", "hx");

fn gs() -> Result<()> {
    $(git status --short --branch)?;
    Ok(())
}
```
