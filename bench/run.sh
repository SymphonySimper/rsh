#!/usr/bin/env bash
# Usage: bench/run.sh <rsh-run>. Compares speed and memory with bash and dash.
set -euo pipefail
rsh=$(realpath "$1")
cd "$(dirname "$0")"
results=$(mktemp)
trap 'rm "$results"' EXIT

for name in hello loop calls programs; do
    echo "== $name"
    hyperfine -N --style none --warmup 1 --min-runs 5 --max-runs 30 --export-csv "$results" \
        -n rsh "$rsh $name.rsh" -n dash "dash $name.sh" -n bash "bash $name.sh"
    awk -F, 'NR == 1 { for (i = 1; i <= NF; i++) column[$i] = i; next }
        { printf "%-5s %8.2f ms, fastest %8.2f ms\n", $1, $column["time_wall_clock_mean"] * 1000, $column["time_wall_clock_min"] * 1000 }' "$results"
    # The programs they start use more memory than the shells do.
    if [ "$name" = programs ]; then continue; fi
    for shell in "$rsh $name.rsh" "dash $name.sh" "bash $name.sh"; do
        memory=$(command time -f %M $shell 2>&1 >/dev/null | tail -1)
        awk -v m="$memory" -v s="${shell%% *}" 'BEGIN { n = split(s, p, "/"); printf "%-8s %6.1f MB\n", p[n], m / 1024 }'
    done
done
