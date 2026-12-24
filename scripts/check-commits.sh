#!/usr/bin/env bash
# Checks messages of commits, as AGENTS.md describes them.
#   scripts/check-commits.sh --file <message>    one that is being written
#   scripts/check-commits.sh <commit>...
set -uo pipefail
cd "$(git rev-parse --show-toplevel)" || exit 1
areas="$(cd crates && printf '%s|' *)bench|docs|scripts|repo|treewide"

check() { # <name to show> <message>
    local subject body line hash bad=0
    refuse() {
        echo "$name: $1" >&2
        bad=1
    }
    local name=$1
    subject=$(head -n 1 <<<"$2")
    body=$(tail -n +3 <<<"$2")
    [[ $subject =~ ^($areas):\ [^[:space:]] ]] || refuse "the subject must start with an area: ${areas//|/, }"
    [[ $subject =~ ^[a-z]+:\ [A-Z][a-z] ]] && refuse "no capital after the colon"
    [[ $subject == *. ]] && refuse "no full stop after the subject"
    [ ${#subject} -le 75 ] || refuse "the subject has ${#subject} characters, more than 75"
    [ -z "$(sed -n 2p <<<"$2")" ] || refuse "leave the second line empty"
    grep -qvE '^([A-Z][A-Za-z-]+: .*)?$' <<<"$body" || refuse "the body must say why the change is needed"
    while IFS= read -r line; do
        case $line in
            Signed-off-by:*) refuse "only the person themselves can sign off" ;;
            Fixes:*)
                if [[ $line =~ ^Fixes:\ ([0-9a-f]{12})\ \(\"(.*)\"\)$ ]]; then
                    hash=${BASH_REMATCH[1]}
                    [ "$(git log -1 --format=%s "$hash" 2>/dev/null)" = "${BASH_REMATCH[2]}" ] ||
                        refuse "no commit $hash with that subject"
                else
                    refuse 'write it as: Fixes: <12-character hash> ("<subject>")'
                fi
                ;;
            *) [ ${#line} -le 75 ] || [[ $line != *' '* ]] || refuse "wrap at 75 columns: $line" ;;
        esac
    done <<<"$body"
    return $bad
}

if [ "${1:-}" = --file ]; then
    # Without the comments that git adds, and the changes below its line.
    check "commit message" "$(sed '/^# -* >8 -*$/,$d; /^#/d' "$2" | git stripspace)"
    exit
fi
failed=0
for commit in "$@"; do
    check "$(git log -1 --format='%h' "$commit")" "$(git log -1 --format=%B "$commit")" || failed=1
done
exit $failed
