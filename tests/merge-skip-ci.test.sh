#!/usr/bin/env bash
# Run: tests/merge-skip-ci.test.sh. merge-when-green.sh --owner-skip-ci with a fake gh (checks still running or
# failed) and a fake loom (the owner's answer to `gate skip-ci`): nothing is written to GitHub.
set -euo pipefail
r="$(cd "$(dirname "$0")/.." && pwd)"
t="$(mktemp -d)"; trap 'rm -rf "$t"' EXIT
mkdir -p "$t/bin"
cat >"$t/bin/gh" <<'GH'
#!/usr/bin/env bash
echo "gh $*" >>"$FAKE_LOG"
case "$*" in
  "pr view"*"state,isDraft"*) echo "OPEN false UNSTABLE release abc1234";;
  "api repos/"*"/compare/"*) echo 0;;
  "pr checks"*) echo "$FAKE_CHECKS";;
  "pr merge"*) echo merged;;
  "pr view"*"baseRefName,mergeCommit"*) echo "release m3rg3d false abc1234 cer-9-x";;
  *) exit 0;;
esac
GH
cat >"$t/bin/loom" <<'LOOM'
#!/usr/bin/env bash
echo "loom $*" >>"$FAKE_LOG"
case "$*" in
  "--json sync gh --pr "*) echo '{"pr":{"own":true,"work_id":"CER-9","head_sha":"abc1234","base":"release"}}';;
  "sync gh --pr "*) ;;
  "--json gate check --pr "*) echo '{"ok":true}';;
  "--json gate skip-ci "*)
    echo "{\"decision\":\"D-7\",\"asked\":{\"failed\":$FAKE_NAMED}}"; exit "$FAKE_SKIP";;
  "gate skip-ci "*"--merged") ;;
  *) echo "unexpected loom $*" >&2; exit 1;;
esac
LOOM
chmod +x "$t/bin/gh" "$t/bin/loom"
export PATH="$t/bin:$PATH" FAKE_LOG="$t/log" MWG_TIMEOUT_SEC=3 MWG_POLL_SEC=1
M="$r/scripts/merge-when-green.sh"
ok() { echo "ok   $1"; }; bad() { echo "FAIL $1" >&2; cat "$t/log" "$t/err" >&2; exit 1; }
chk() { [[ "$2" == "$3" ]] && ok "$1" || bad "$1 (got '$2', want '$3')"; }
mwg() { : >"$t/log"; code=0; "$M" acme/w 42 --owner-skip-ci --keep-branch >"$t/out" 2>"$t/err" || code=$?; }
merges() { grep -c 'gh pr merge' "$t/log" || true; }
running='[{"name":"build","bucket":"pending"},{"name":"lint","bucket":"pass"}]'

FAKE_CHECKS="$running" FAKE_SKIP=0 FAKE_NAMED='[]' mwg
chk "the owner's Merge now merges with checks still running" "$code" 0
chk "merged once" "$(merges)" 1
grep -q 'gate skip-ci --pr https://github.com/acme/w/pull/42 --head abc1234 --pending build' "$t/log" \
  && ok "asks with the head and the running check" || bad "skip-ci call"
grep -q 'gate skip-ci .*--merged' "$t/log" && ok "records the early merge on the item" || bad "no --merged record"

FAKE_CHECKS="$running" FAKE_SKIP=5 FAKE_NAMED='[]' mwg
chk "an unanswered question does not merge" "$(merges)" 0
grep -q 'Asked the owner whether to merge acme/w#42 before CI finishes (D-7)' "$t/err" && ok "says it waits on D-7" || bad "wait message"

FAKE_CHECKS="$running" FAKE_SKIP=3 FAKE_NAMED='[]' mwg
chk "Wait for CI refuses the early merge" "$(merges)" 0
chk "and waits for the checks until the timeout" "$code" 1

FAKE_CHECKS='[{"name":"build","bucket":"pending"},{"name":"lint","bucket":"fail"}]' FAKE_SKIP=0 FAKE_NAMED='[]' mwg
chk "a failed check the question didn't name still blocks" "$(merges)" 0
grep -q 'lint' "$t/err" && ok "names the failed check" || bad "failed check message"

FAKE_CHECKS='[{"name":"build","bucket":"pending"},{"name":"lint","bucket":"fail"}]' FAKE_SKIP=0 FAKE_NAMED='["lint"]' mwg
chk "a failed check the owner was asked about merges" "$(merges)" 1

two_lints='[{"name":"lint","bucket":"fail","link":"https://ci/1"},{"name":"lint","bucket":"fail","link":"https://ci/2"}]'
FAKE_CHECKS="$two_lints" FAKE_SKIP=0 FAKE_NAMED='["lint (https://ci/1)"]' mwg
chk "a second failed check of the same name the question didn't name still blocks" "$(merges)" 0
grep -q 'gate skip-ci .*--failed lint (https://ci/1) --failed lint (https://ci/2)' "$t/log" \
  && ok "asks about each failed check by its name and link" || bad "skip-ci names the checks by link"
FAKE_CHECKS="$two_lints" FAKE_SKIP=0 FAKE_NAMED='["lint (https://ci/1)","lint (https://ci/2)"]' mwg
chk "both named, it merges" "$(merges)" 1

FAKE_CHECKS='[{"name":"build","bucket":"pass"}]' FAKE_SKIP=0 FAKE_NAMED='[]' mwg
chk "green checks merge without asking" "$(grep -c 'gate skip-ci' "$t/log" || true)" 0
