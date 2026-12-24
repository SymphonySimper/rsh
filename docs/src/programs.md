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

`*` does not expand in a script. Use `{..glob("*.txt")?}`, which fails clearly if something is wrong. At the prompt, `*` works.

## Pipes and files

`|`, `<`, `>` and `>>` work as in other shells. If any program in a pipe fails, the whole command does. A program that stops early because the next one has seen enough, as with `head`, has not failed.

```rsh
$(sort < names.txt | uniq > unique.txt)?;
```

## Failure

A program that fails gives an error with its exit status:

```rsh
match $(grep -q TODO notes.txt) {
    Ok(_) => print("there is more to do"),
    Err(e) => print("grep ended with {e.code}"),
}
```

A script does not start if a program that it names is missing. Test for one that is optional with `program::has("name")`.
