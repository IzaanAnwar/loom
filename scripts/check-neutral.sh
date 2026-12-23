#!/usr/bin/env bash
# Fails when one company's names come back into loom: its GitHub org, its product, its owner, its people or its item
# key (scripts/neutral-names.txt). loom names no org, repo, person or key; those values live in the user's config
# (`loom config`). Checks tracked and new files. loom/tests/hygiene.rs reads the same list.
# Run: scripts/check-neutral.sh [dir]   (default: this repo)
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="${1:-$(git -C "$here" rev-parse --show-toplevel)}"
names="$here/neutral-names.txt"
pattern=""
while IFS= read -r line; do
  case "$line" in '' | '#'*) continue ;; esac
  case "$line" in
    # A letter after a backslash is an escape (`\n` in a source string), not part of the word.
    word:*) alt="(^|[^a-z]|\\\\[a-z])${line#word:}([^a-z]|$)" ;;
    *) alt="$line" ;;
  esac
  pattern="${pattern:+$pattern|}$alt"
done <"$names"
cd "$root"
# The list names them.
allow=(':!scripts/neutral-names.txt')
if hits="$(git grep --untracked -nIiE "$pattern" -- . "${allow[@]}")"; then
  echo "check-neutral: a company-specific name is back (put the value in config instead):" >&2
  echo "$hits" >&2
  exit 1
fi
echo "check-neutral: ok"
