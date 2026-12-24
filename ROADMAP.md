# Roadmap

What is planned, in order. The examples show the idea, not a final form.

## `open`: open things as a double click would

`open report.pdf`, `open .` and `open https://example.com` start the right program and return at once. In a script it is `os::open(target)?`.

- Linux: `xdg-open`.
- macOS: `open`.
- Windows: `start`, which is not a program but part of `cmd`. The same can be done without `cmd` and its quoting rules, by asking Explorer.

A missing file is an error from rsh itself, as these programs often fail without saying anything.

## `^`: run the program, not the command of the shell

`^ls -la` runs the program called `ls`, even though the shell has an `ls`. Completion then offers that program's own options.

At the prompt, `^` is short for a function that scripts can call too. It is only needed when names clash, so it is never required for programs such as `git`.

## `run`: a project's own commands, instead of `just`

A project has a file `run.rsh`. Each public function in it is a command, its parameters are the arguments, and its comment is the help:

```text
/// Build everything
pub fn build(target: str = "linux", release: bool = false) { ... }

/// Run the tests, after a build
pub fn test(names: List<str>) {
    build();
    ...
}
```

```text
~/projects/api
> run build windows --release
> run test parser lexer
```

- `run` alone lists the commands. Tab completes them, their options, and the values of an enum.
- Arguments are checked against the types before anything starts: `run build --relase` says what was meant.
- A `bool` becomes `--release`, a parameter with a default can be left out, and a `List` takes the rest.
- One command needs another by calling it. There is no second language for dependencies.
- It is found from any directory below, and runs in the directory of the file.
- `rsh-run` can do it as well, so it works in CI without the shell.

This needs `pub` and default values for parameters in the language. A script could describe its own arguments the same way, with `fn main(input: path, verbose: bool = false)`, so there is only one way to learn.
