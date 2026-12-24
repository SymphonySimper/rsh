# Async and background work

There are three ways in which things happen at the same time: lines at the prompt that end with `&`, tasks in a script, and what the shell does by itself.

## At the prompt

End a line with `&` to run all of it in the background. The prompt is back at once:

```text
~/projects/api
> cargo test && cargo build --release &
[1] cargo test && cargo build --release
~/projects/api
>
```

When it has ended, the next prompt says how it went:

```text
[1] failed with status 101 after 12s: cargo test && cargo build --release  (`tasks 1` shows its output)
```

- `tasks` lists those that are running, and the last 20 that have ended.
- `tasks 1` shows the output of one, also while it is running. The last 256 kB are kept.
- `tasks -k 1` stops one, with the programs it has started.

Such a line keeps the directory it was started in, whatever you do with `cd` afterwards, and has copies of the variables it uses. It cannot read the keyboard, so a program that asks for a password fails instead of waiting. Leaving the shell stops what is still running, after asking you to say `exit` twice.

There is no `fg`, `bg` or Ctrl+Z. Decide at the start whether something runs in the background; for something to come back to, open another tab.

## In a script

`spawn` starts work in the background and goes on at once. `wait` gives its result.

```rsh
use std::task;

let tests = task::spawn(|| $(cargo test));
let lints = task::spawn(|| $(cargo clippy));
tests.wait()?;
lints.wait()?;
```

For the same work on many things, `par_map` uses every core, and keeps the order:

```rsh
use std::time;

fn slow_square(n: int) -> int {
    time::sleep(0.01);
    n * n
}
print([1, 2, 3, 4].par_map(slow_square));
```
```output
[1, 4, 9, 16]
```

### Coming from async and await

There is no `async` and no `await`. Any function can run in a task, and does not have to be written for it.

| In async Rust | In rsh |
| --- | --- |
| `tokio::spawn(work())` | `task::spawn(work)` |
| `handle.await` | `task.wait()` |
| `join_all(...)` | `list.par_map(...)` |
| `sleep(...).await` | `time::sleep(...)` |

### What to expect

- A task works with copies of the values it uses, so two of them can never change the same thing.
- Lines that tasks print stay whole. With `par_map`, all that one item prints stays together.
- A script waits for its tasks before it ends. If one failed and nobody asked for its result, the script fails with that error. If the script itself fails first, it does not wait.
- Tasks cannot read the keyboard. All tasks share the current directory, so `cd` fails in one: use full paths. A line with `&` is different, as it has a shell of its own.
- At the prompt, a task goes on while you type. The shell's own commands, such as `ls`, are not available in `$(...)` inside a task, only programs.

## What the shell does by itself

The shell never makes you wait for anything but the command you have run:

- The prompt does not wait for the git branch.
- History is read and saved in the background, and so are the directories that `cd` adds for `z`.
- Tab looks for files, branches and man pages in the background. If a network drive is slow, you can go on typing. The answer appears when it is there, unless the line has changed by then.
- The finder shows files while it is still looking for more.
