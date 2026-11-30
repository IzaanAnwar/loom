#!/usr/bin/env bash
# codex-review.sh BRIEF_FILE REPO_DIR OUT_FILE [MODEL]
# One read-only review round through the Codex CLI, for `[review.external]`:
#   command = "<this dir>/codex-review.sh {brief} {repo} {out} {model}"
# MODEL is a Codex model id, or a glob (`gpt-*-mini`) for the newest catalog model matching it; empty, Codex's
# default. Exit codes: 0 review written to OUT_FILE; 3 the model is unavailable (usage limit, quota, 429, no match,
# no codex): loom falls back to a fresh Claude reviewer; 1 any other failure (not an approval).
set -uo pipefail

brief=${1:?brief file}; repo=${2:?repo dir}; out=${3:?output file}; want=${4:-}
[ -s "$brief" ] || { echo "codex-review: empty brief $brief" >&2; exit 1; }
[ -d "$repo" ] || { echo "codex-review: no repo dir $repo" >&2; exit 1; }
command -v codex >/dev/null || { echo "codex-review: codex CLI not installed" >&2; exit 3; }

model=$want
case "$want" in
*'*'*|*'?'*)
  model=$(codex debug models 2>/dev/null | WANT="$want" python3 -I -c '
import fnmatch, json, os, re, sys
d = json.load(sys.stdin)
ms = d if isinstance(d, list) else d.get("models") or d.get("data") or []
ids = [m.get("slug") or m.get("id") or m.get("model") for m in ms if isinstance(m, dict)]
hits = [i for i in ids if i and fnmatch.fnmatchcase(i, os.environ["WANT"])]
key = lambda i: [int(p) for p in re.findall(r"[0-9]+", i)]
print(max(hits, key=key) if hits else "")
' 2>/dev/null)
  [ -n "$model" ] || { echo "codex-review: no model matching $want in the Codex catalog" >&2; exit 3; } ;;
esac
model_args=()
[ -n "$model" ] && model_args=(-m "$model")

effort=${REVIEW_EFFORT:-high}
err="${out}.log"
# Codex is its own session: the caller's Claude Code markers stay out of its shells.
env -u CLAUDE_CODE_SESSION_ID -u CLAUDECODE codex exec --ephemeral --skip-git-repo-check -s read-only -C "$repo" \
  ${model_args[@]+"${model_args[@]}"} -c "model_reasoning_effort=\"$effort\"" -o "$out" - <"$brief" >/dev/null 2>"$err"
rc=$?

tokens=$(grep -A1 -i '^tokens used' "$err" | tail -1 | tr -d ', ')
if [ $rc -ne 0 ] || [ ! -s "$out" ]; then
  # Codex echoes everything it read to stderr, so only its own error lines decide "unavailable".
  errlines=$(grep -E '^(ERROR|Error|error)[: ]|stream error|unexpected status|^\[[0-9T:.-]+Z?\] (ERROR|error)' "$err" | tail -5)
  if printf '%s' "$errlines" | grep -q -i -E "usage limit|usage_limit|rate.?limit|quota|too many requests|\b429\b|insufficient_quota"; then
    echo "codex-review: model unavailable (${model:-default}): $(printf '%s' "$errlines" | tail -1)" >&2
    exit 3
  fi
  echo "codex-review: codex failed (exit $rc); log $err: ${errlines:-$(tail -3 "$err")}" >&2
  exit 1
fi
echo "codex-review: model=${model:-default} effort=$effort tokens=${tokens:-unknown}"
