# Doing things at the same time

`spawn` starts work in the background and goes on at once. `wait` gives its result.

```rsh
let tests = spawn(|| $(cargo test));
let lints = spawn(|| $(cargo clippy));
tests.wait()?;
lints.wait()?;
```

For the same work on many things, `par_map` uses every core, and keeps the order:

```rsh
fn slow_square(n: int) -> int {
    sleep(0.01);
    n * n
}
print([1, 2, 3, 4].par_map(slow_square));
```
```output
[1, 4, 9, 16]
```

There is no `async` and no `await`. Any function can run in a task, and does not have to be written for it.

## What to expect

- A task works with copies of the values it uses, so two of them can never change the same thing.
- Lines that tasks print stay whole. With `par_map`, all that one item prints stays together.
- A script waits for its tasks before it ends. If one failed and nobody asked for its result, the script fails with that error. If the script itself fails first, it does not wait.
- Tasks cannot read the keyboard. All tasks share the current directory, so `cd` fails in one: use full paths.
- At the prompt, a task goes on while you type. The shell's own commands, such as `ls`, are not available in `$(...)` inside a task, only programs.
