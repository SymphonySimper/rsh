# Running programs

`cmd!("...")` is a program and its arguments. It runs once you say how, as in Rust:

```rsh
cmd!("cargo build --release").status()?.exit_ok()?;

let branch = cmd!("git branch --show-current").output()?.exit_ok()?.stdout.trim_end();
```

- `status()` shows what the program writes, and gives an `ExitStatus`.
- `output()` keeps what it writes, and gives an `Output` with `status`, `stdout`, `stderr` and `elapsed`. The text is complete, with the line break at the end, so you often want `.trim_end()`.

## How long it took

`elapsed` is a `Duration`. As text it is written for people, such as `350ms`, `2.5s` or `20m 5s`, and `.as_secs_f64()` is for calculating. To measure anything else, keep the moment when it started:

```rsh
let start = Instant::now();
cmd!("cargo build --release").status()?.exit_ok()?;
let took = start.elapsed();
print("built in {took}");
if took.as_secs_f64() > 60.0 {
    print("time for a coffee");
}
```

Durations can be compared and sorted: `runs.sorted_by(|run| run.elapsed)`.

## Failure

Both only fail if the program cannot start. When the program itself fails, that is up to you. `.exit_ok()?` stops the script:

```rsh
fn publish() -> Result<()> {
    cmd!("cargo test").status()?.exit_ok()?;
    cmd!("git push").status()?.exit_ok()
}
```

For some programs, the status is an answer:

```rsh
if cmd!("grep -q draft notes.txt").status()?.success() {
    print("not finished yet");
}
```

You cannot forget about it. A status that nobody looks at is refused, and so is a command that never runs:

```rsh,refused
cmd!("cargo test").status()?;
```

A script does not start if a program that it names is missing. That is not so for one that it asks for with `program::has("name")`, which is optional.

## Arguments

`{x}` is always exactly one argument. Spaces, quotes and `*` in it mean nothing special, so there is nothing to quote and nothing to forget. `{..list}` is one argument for each item.

```rsh
let message = "it's done; $(really)";
let files = ["a b.txt", "c.txt"];
cmd!("git add {..files}").status()?.exit_ok()?;
cmd!("git commit -m {message}").status()?.exit_ok()?;
```

Text in single quotes is one argument too, and stays as it is, also with braces:

```rsh
cmd!("docker ps --format '{{.Names}} {{.Status}}'").status()?.exit_ok()?;
```

Nothing else is special. `*`, `|`, `>`, `&&`, `$` and `~` are refused without quotes, and the message says what to write instead. For files that match, that is `{..fs::glob("*.txt")?}`.

## Pipes and files

`.pipe` sends the output to another command, `.input` gives a program text to read, and `.write` and `.append` send the output to a file:

```rsh
cmd!("sort names.txt").pipe(cmd!("uniq")).write("unique.txt").status()?.exit_ok()?;

let loud = cmd!("tr a-z A-Z").input("some text").output()?.exit_ok()?.stdout;
```

If any program in a pipe fails, the whole command does. A program that stops early because the next one has seen enough, as with `head`, has not failed.

`.env` sets a variable for this command only, and `.current_dir` runs it somewhere else. In a pipe, they are for all programs before them.

```rsh
cmd!("npm run build").env("NODE_ENV", "production").current_dir("web").status()?.exit_ok()?;
```

A command is a value like any other. Each of these methods gives a new one, and leaves the old as it is:

```rsh
fn quietly(command: Command) -> Result<()> {
    command.env("CI", "1").output()?.exit_ok()?;
    Ok(())
}

quietly(cmd!("cargo doc"))?;
```

## Commands of the shell

`ls`, `cp`, `cd` and others that you type at the prompt are short for functions, and only exist there. A script calls the function, which works the same on every system and says what went wrong:

```rsh
use std::fs;

fs::copy("notes.txt", "backup")?;
```

So `cmd!("cp notes.txt backup")` is refused, and the message names the function. If you need the program of that name after all, write `^` before it: `cmd!("^cp -a notes backup")`. This works at the prompt too, where `^ls` runs the program and `ls` the command of the shell. Other programs need no `^`.
