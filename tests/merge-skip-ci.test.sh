#!/usr/bin/env bash
# Run: tests/merge-skip-ci.test.sh. merge-when-green.sh --owner-skip-ci with a fake gh (checks still running or
# failed) and a fake loom whose gate passes the owner's own early merge and refuses an agent's: nothing is written to
# GitHub. loom's own tests judge the gate.
set -euo pipefail
r="$(cd "$(dirname "$0")/.." && pwd)"
t="$(mktemp -d)"; trap 'rm -rf "$t"' EXIT
mkdir -p "$t/bin"
cat >"$t/bin/gh" <<'GH'
#!/usr/bin/env bash
echo "gh $*" >>"$FAKE_LOG"
case "$*" in
  "pr view"*"state,isDraft"*) echo "OPEN false UNSTABLE release abc1234";;
  "pr view"*"state,mergeCommit"*) echo "MERGED m3rg3d";;
  "api repos/"*"/compare/"*) echo 0;;
  "api repos/"*"/commits/m3rg3d "*) echo "p4r3nt abc1234";;
  "pr checks"*) echo "$FAKE_CHECKS";;
  "pr merge"*) echo merged;;
  "pr view"*"baseRefName,mergeCommit"*) echo "release m3rg3d false abc1234 item-9-x";;
  *) exit 0;;
esac
GH
cat >"$t/bin/loom" <<'LOOM'
#!/usr/bin/env bash
echo "loom $*" >>"$FAKE_LOG"
case "$*" in
  "--json sync gh --pr "*) echo '{"pr":{"own":true,"work_id":"ITEM-9","head_sha":"abc1234","base":"release"}}';;
  "sync gh --pr "*) ;;
  "--json gate check --pr "*)
    if [[ "$FAKE_AGENT" == 1 && "$*" == *--early* ]]; then
      echo '{"ok":false,"refused":"an agent never merges acme/w#42 before CI is green"}'; exit 5
    fi
    echo '{"ok":true}';;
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

FAKE_CHECKS="$running" FAKE_AGENT=0 mwg
chk "the owner's own early merge merges with checks still running" "$code" 0
chk "merged once" "$(merges)" 1
grep -q 'gate check .*--early' "$t/log" && ok "the gate judges the early merge" || bad "no --early on the gate check"
chk "nothing asks the owner" "$(grep -c 'gate early\|decide' "$t/log" || true)" 0

FAKE_CHECKS="$failing" FAKE_AGENT=0 mwg
chk "the owner's own early merge goes over a failed check" "$(merges)" 1
chk "and says it merged" "$code" 0

FAKE_CHECKS="$running" FAKE_AGENT=1 mwg
chk "an agent's --owner-skip-ci never merges" "$(merges)" 0
chk "and is refused at once" "$code" 5
grep -q 'never merges acme/w#42 before CI is green' "$t/err" && ok "says why" || bad "refusal message"

plain() { : >"$t/log"; code=0; "$M" acme/w 42 --keep-branch >"$t/out" 2>"$t/err" || code=$?; }
FAKE_CHECKS="$failing" FAKE_AGENT=1 plain
chk "a failed check blocks a merge without --owner-skip-ci" "$(merges)" 0
grep -q 'lint (https://ci/l)' "$t/err" && ok "names the failed check by its link" || bad "failed check message"

FAKE_CHECKS='[{"name":"build","bucket":"pass","link":"https://ci/b"}]' FAKE_AGENT=1 plain
chk "green checks merge" "$(merges)" 1
chk "and say they merged" "$code" 0
echo "all passed"
