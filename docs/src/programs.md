# Running programs

`$(...)` runs a program, and gives its output without the line break at the end:

```rsh
let branch = $(git branch --show-current)?;
let changed = $(git status --short | wc -l)?.trim().parse_int()?;
```

As a statement on its own, the output goes to the terminal instead:

```rsh
$(cargo build --release)?;
```

## Arguments

`{x}` is always exactly one argument. Spaces, quotes and `*` in it mean nothing special, so there is nothing to quote and nothing to forget. `{..list}` is one argument for each item.

```rsh
let message = "it's done; $(really)";
let files = ["a b.txt", "c.txt"];
$(git add {..files})?;
$(git commit -m {message})?;
```

`*` does not expand in a script. Use `{..fs::glob("*.txt")?}`, which fails clearly if something is wrong. At the prompt, `*` works.

## Pipes and files

`|`, `<`, `>` and `>>` work as in other shells. `<<<` passes text instead of a file. If any program in a pipe fails, the whole command does. A program that stops early because the next one has seen enough, as with `head`, has not failed.

```rsh
$(sort < names.txt | uniq > unique.txt)?;
let loud = $(tr a-z A-Z <<< "some text")?;
```

## Commands of the shell

`ls`, `cp`, `cd` and others that you type at the prompt are short for functions, and only exist there. A script calls the function, which works the same on every system and says what went wrong:

```rsh
use std::fs;

fs::cp("notes.txt", "backup")?;
```

So `$(cp notes.txt backup)` is refused, and the message names the function. If you need the program of that name after all, write `^` before it: `$(^cp -a notes backup)`. This works at the prompt too, where `^ls` runs the program and `ls` the command of the shell. Other programs need no `^`.

## Failure

A program that fails gives an error with its exit status:

```rsh
match $(grep -q TODO notes.txt) {
    Ok(_) => print("there is more to do"),
    Err(e) => print("grep ended with {e.code}"),
}
```

A script does not start if a program that it names is missing. Test for one that is optional with `program::has("name")`.
