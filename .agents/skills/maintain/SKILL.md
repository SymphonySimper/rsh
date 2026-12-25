---
name: maintain
description: Clean up the rsh repository without changing what it does. Finds over-engineered, repeated or dead code and makes it simpler, or proves that it has to be that way; removes tests that protect nothing; corrects comments and docs that are no longer true; and shows that speed, memory and size did not get worse. Use it whenever the user asks for maintenance, a cleanup, a tidy-up, simpler or DRY code, less code, useless tests, outdated comments or docs, or a check for slowdowns, for all of rsh or a part of it, even if they do not say "maintain".
---

# Maintain rsh

The result is less to read that does the same. `AGENTS.md` has the rules, and the checks behind `just test` already find what a tool can find: unused code, long files, eight repeated lines. Look for what needs judgement, and do not repeat their work.

An argument names a crate, a file or a range of commits. Without one, take the whole repository, one crate at a time, and finish each before the next. A pass that finds nothing is a good result: do not make changes to have something to show.

## 1. Start from a known state

The tree must be clean and `just test` must pass. If not, tell the user instead of cleaning on top of it. Then keep the programs of now, to compare with:

```sh
just build
mkdir -p target/before
cp target/x86_64-unknown-linux-gnu/release/{rsh,rsh-run} target/before/
```

## 2. Read, and note candidates

Read whole files: over-engineering shows in how parts fit together, and a search does not find it. Change nothing yet, as a later file often explains an earlier one.

**Too much machinery**
- A type, trait, macro, closure or parameter with only one use, or that always gets the same value.
- A function that only calls another, or state that could be worked out when needed.
- Handling for something that cannot happen, because the checker or the caller rules it out.
- Code of our own for what `std` or a dependency that we have already does.

**Said twice**
- The same decision in two places, even in different words. Similar lines that would change for different reasons are not repetition: joining them makes both harder to change.
- A list that copies another one instead of reading it.

**Tests that protect nothing**
- It passes whatever the code does, repeats the implementation, or tests `std`.
- Another test fails for each mistake that it would catch.

**No longer true**
- Comments, `docs/`, `README.md`, `AGENTS.md`, `ROADMAP.md` and `examples/` that name what has moved, or describe what the code used to do. Compare them with the code, not with each other.
- Comments that only say what the next line does. Those that say why are worth keeping.

## 3. Validate each candidate

Complexity here often has a reason, such as a slow drive, Windows, or a copy that a hot loop must avoid. Before touching anything, find that reason: read its comment, all callers, the tests, and `git log -S'<name>'` or `git blame`, as the commit messages say why.

- **No reason, or it is gone**: make it simpler.
- **A reason that you can confirm**: keep it. If the code does not say why, add that in a comment, so that the next pass does not ask again.
- **"It is faster"**: measure it both ways, as in step 5. Keep it only if the difference is real.
- **You cannot tell**: leave it, and put it in the report.

To validate a test, break the code that it is about and run the tests. If only this one fails, it is needed. If others fail too, for every such mistake, it can go. If none fails, repair the test rather than delete it, unless what it covers does not matter. Undo the break afterwards.

## 4. Change one thing at a time

Each finding is a commit of its own, with `just test` passing, so that any of them can be reverted alone. The body says why the old form was not needed. Deleting is better than rewriting, and a rewrite that is not clearly easier to read is not worth it.

Ask the user first, with the reason and what would be lost, before anything that:
- changes what a user can see: the language, a command, an option, a message or a key;
- removes a feature, or makes something slower or larger;
- weakens a check, or adds a dependency.

A bug that you find on the way is a fix, with a test and a commit of its own.

If the same kind of problem keeps coming up and a tool could find it, suggest a check in `crates/dev/tests/rules.rs`.

## 5. Compare the performance

Do this after each change to code that scripts run through (`crates/core`, `crates/run`), and once at the end. Run `just build`, then count instructions, which vary by about 0.2% between runs:

```sh
cd bench
nix shell nixpkgs#perf -c sh -c '
for script in hello loop calls; do
    for dir in before x86_64-unknown-linux-gnu/release; do
        perf stat -x, -r 5 -e instructions:u ../target/$dir/rsh-run $script.rsh 2>&1 >/dev/null |
            cut -d, -f1 | sed "s|^|$script $dir |"
    done
done'
```

More than 1% is a real difference. Instructions do not show waiting, memory or cache misses, so also run `just bench` before the first change and at the end, and compare the sizes of the programs in `target/before` with the new ones. Its times are noisy: the same program can differ by 20% on `hello`. Only believe a difference that appears again when you repeat it, with nothing else running.

These scripts only cover a small part of the language, and nothing of the shell. For a change elsewhere, write a script for that path in a temporary directory and compare with it. In `crates/shell`, look at what happens for each key and each prompt: no new work, and nothing that waits.

If something got worse, find the commit and undo it, or ask the user if the simpler code is worth the cost. Never leave it out of the report.

## 6. Finish

Run `just test`, and `just test-windows` if platform code changed (without `DISPLAY` and `WAYLAND_DISPLAY`, or Wine opens windows). Run `just docs` if docs changed. Then delete `target/before`.

Report briefly:
- what is simpler now, by commit, and how many lines went;
- what looked too complex but is needed, and why;
- what you left for the user to decide;
- instructions, memory and size, before and after;
- anything that you did not look at or could not check.
