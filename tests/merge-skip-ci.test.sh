#!/usr/bin/env bash
# Run: tests/merge-skip-ci.test.sh. merge-when-green.sh --owner-skip-ci with a fake gh (checks still running or
# failed) and a fake loom (`gate early` allows the early merge, or refuses it as the owner didn't confirm): nothing is
# written to GitHub. loom's own tests judge which checks an early merge covers.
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
  "--json gate early --pr "*)
    if [[ "$FAKE_EARLY" == 0 ]]; then echo '{"allowed":true,"words":"Let Kaze merge acme/w#42 now at abc1234"}'
    else echo '{"error":{"message":"the owner did not confirm"}}'; fi
    exit "$FAKE_EARLY";;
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
running='[{"name":"build","bucket":"pending","link":"https://ci/b"},{"name":"lint","bucket":"pass","link":"https://ci/l"}]'
failing='[{"name":"build","bucket":"pending","link":"https://ci/b"},{"name":"lint","bucket":"fail","link":"https://ci/l"}]'

FAKE_CHECKS="$running" FAKE_EARLY=0 mwg
chk "an allowed early merge merges with checks still running" "$code" 0
chk "merged once" "$(merges)" 1
grep -q 'loom --json gate early --pr https://github.com/acme/w/pull/42 --head abc1234' "$t/log" \
  && ok "allows the early merge of exactly this head through loom" || bad "gate early call"
grep -q 'gate check .*--early' "$t/log" && ok "the gate judges the early merge" || bad "no --early on the gate check"
grep -q 'Let Kaze merge acme/w#42 now at abc1234' "$t/out" && ok "says what was allowed" || bad "allowed words"

FAKE_CHECKS="$failing" FAKE_EARLY=0 mwg
chk "an allowed early merge goes over a failed check it named" "$(merges)" 1

FAKE_CHECKS="$running" FAKE_EARLY=3 mwg
chk "without the owner's confirmation it doesn't merge early" "$(merges)" 0
chk "and waits for the checks until the timeout" "$code" 1
grep -q 'waiting for CI' "$t/err" && ok "says it waits for CI" || bad "wait message"
grep -q 'gate check .*--early' "$t/log" && bad "a refused early merge reached the gate" || ok "no --early after a refusal"

FAKE_CHECKS="$failing" FAKE_EARLY=3 mwg
chk "a failed check blocks without an early merge" "$(merges)" 0
grep -q 'lint (https://ci/l)' "$t/err" && ok "names the failed check by its link" || bad "failed check message"

FAKE_CHECKS='[{"name":"build","bucket":"pass","link":"https://ci/b"}]' FAKE_EARLY=0 mwg
chk "green checks merge without an early merge" "$(grep -c 'gate early' "$t/log" || true)" 0
chk "and merge" "$(merges)" 1
echo "all passed"
