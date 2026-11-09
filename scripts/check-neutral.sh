#!/usr/bin/env bash
# Fails when one company's names come back into loom: its GitHub org, its product, its owner or its people. loom names no org,
# repo or person; those values live in the user's config (`loom config`). Checks tracked and new files.
# Run: scripts/check-neutral.sh [dir]   (default: this repo)
set -euo pipefail
root="${1:-$(git -C "$(dirname "$0")" rev-parse --show-toplevel)}"
cd "$root"
# The org, product and owner, the old prod tag prefix, the owner's second Claude config dir and teammates' names.
pattern='seaionl|certping|izaan|btoc|claude-alt|owais|sameera|(^|[^a-z])sai([^a-z]|$)'
# This file names the pattern.
allow=(':!scripts/check-neutral.sh')
if hits="$(git grep --untracked -nIiE "$pattern" -- . "${allow[@]}")"; then
  echo "check-neutral: a company-specific name is back (put the value in config instead):" >&2
  echo "$hits" >&2
  exit 1
fi
echo "check-neutral: ok"
