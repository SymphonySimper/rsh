#!/usr/bin/env bash
# Checks the rules of AGENTS.md that neither the compiler nor Clippy knows.
set -uo pipefail
shopt -s lastpipe # So that `refuse` can set `bad` at the end of a pipe.
cd "$(dirname "$0")/.."
bad=0
# Shows what it reads, if anything, and what to do about it.
refuse() {
    local found
    found=$(cat)
    [ -z "$found" ] && return
    printf '%s\n  = %s\n\n' "$found" "$1" >&2
    bad=1
}
mapfile -t source < <(find crates -path '*/src/*.rs' | sort)
mapfile -t all < <(find crates -name '*.rs' | sort)

awk 'FNR == 601 { print FILENAME }' "${source[@]}" |
    refuse "more than 600 lines: move a subject into a file of its own"
awk 'FNR == 101 { print FILENAME }' AGENTS.md |
    refuse "more than 100 lines: turn rules into checks, or remove some"

# Code that says the same twice. Short lines, `use` and comments do not count.
awk -v size=8 '
    FNR == 1 { n = 0; skip = 0 }
    { line = $0; gsub(/^[ \t]+|[ \t]+$/, "", line) }
    length(line) < 4 || line ~ /^(\/\/|use |#\[)/ { next }
    {
        run[++n] = line
        if (n < size || n < skip) next
        key = ""
        for (i = n - size + 1; i <= n; i++) key = key run[i] "\n"
        if (key in seen) { print FILENAME ":" FNR " repeats " seen[key]; skip = n + size }
        else seen[key] = FILENAME ":" FNR
    }' "${source[@]}" |
    refuse "the same 8 lines twice (the last of them is shown): share them"

grep -nE '^\s*//[^/!].*([;{}]|\),)$' "${all[@]}" |
    refuse "code in a comment: delete it, as git remembers it"
grep -nE '\b(TODO|FIXME|XXX|HACK)\b' "${all[@]}" scripts/*.sh justfile | grep -v '^scripts/check-repo.sh:' |
    refuse "unfinished work belongs in ROADMAP.md"
grep -nE 'rustfmt::skip' "${all[@]}" |
    refuse "let rustfmt lay out all code"

# Files that may tell systems apart. Add one only if no other can do it.
platform='core/src/(builtins|commands|files|paths)|shell/src/(complete|dirs|files|finder|foreground|main|store|tasks|state/mod|state/running)'
grep -nE 'cfg!?\((not\()?(windows|unix|target_os)|cfg!?\(.*\b(windows|unix|target_os)\b' "${source[@]}" |
    grep -vE "^crates/($platform)\.rs:" |
    refuse "code for one system: put it where the others are, listed in $0"

# Each one costs size and memory.
allowed='rsh-core crossterm ctrlc flate2 ignore nix nucleo-matcher regex-lite unicode-width portable-pty vt100'
awk '/^\[/ { on = /dependencies/ } on && /^[a-z]/ { print FILENAME ": " $1 }' crates/*/Cargo.toml |
    while read -r file name; do
        [[ " $allowed " == *" $name "* ]] || echo "$file $name"
    done | refuse "a new dependency: do without, or ask the user before listing it in $0"
awk '/^\[/ { on = /dependencies/ } on && /^[a-z]/ && $1 != "rsh-core" { print FILENAME ": " $1 }' crates/{core,run}/Cargo.toml |
    refuse "the script runner has no dependencies"

find . \( -name target -o -name .git \) -prune -o \( -name 'CLAUDE*.md' -o -name GEMINI.md -o -name .cursorrules \) -print |
    refuse "instructions for all agents go in AGENTS.md"

exit $bad
