#!/usr/bin/env bash
# Fails if a source file has grown too large to be about one thing.
set -euo pipefail
cd "$(dirname "$0")/.."
limit=600
find crates -path '*/src/*.rs' -exec wc -l {} + | awk -v limit=$limit '
    $2 != "total" && $1 > limit { print $2 " has " $1 " lines, more than " limit ": split it"; bad = 1 }
    END { exit bad }'
