#!/usr/bin/env bash
# Run: tests/merge-when-green.test.sh (a fake gh stands for GitHub and a fake loom for the gate; nothing is written to GitHub)
set -euo pipefail
r="$(cd "$(dirname "$0")/.." && pwd)"
t="$(mktemp -d)"; trap 'rm -rf "$t"' EXIT
mkdir -p "$t/bin"
cat >"$t/bin/gh" <<'GH'
#!/usr/bin/env bash
echo "gh $*" >>"$FAKE_LOG"
case "$*" in
  "pr view"*"state,isDraft"*) echo "OPEN false CLEAN release abc123";;
  "api repos/"*"/compare/"*) echo 0;;
  "pr checks"*) echo '[{"name":"build","bucket":"pass"}]';;
  "pr merge"*) echo merged;;
  "pr view"*"baseRefName,mergeCommit"*) echo "release m3rg3d false abc123 cer-131-alerts";;
  "repo view"*) echo main;;
  "api repos/"*"/branches/"*) echo false;;
  "pr list"*) ;;
  "api repos/"*"/git/ref/heads/"*) echo abc123;;
  "api -X DELETE"*) ;;
  *) echo "unexpected gh $*" >&2; exit 1;;
esac
GH
cat >"$t/bin/loom" <<'LOOM'
#!/usr/bin/env bash
echo "loom $*" >>"$FAKE_LOG"
case "$*" in
  "--json sync gh --pr "*) echo "{\"pr\":{\"own\":$FAKE_OWN,\"author_id\":\"$FAKE_AUTHOR\",\"work_id\":${FAKE_WORK:-\"CER-7\"}}}";;
  "sync gh --pr "*) ;;
  "--json gate check --pr "*)
    if [[ -n "${FAKE_CLAIM:-}" ]]; then echo "{\"ok\":false,\"claimed_by\":{\"session_id\":\"$FAKE_CLAIM\",\"session_name\":\"landing navbar\"}}"
    else echo '{"ok":true}'; fi
    # FAKE_OPENS: the gate is open for that many checks, then passes.
    if [[ -f "$FAKE_DIR/opens" ]]; then
      n="$(cat "$FAKE_DIR/opens")"; (( n > 0 )) || exit 0; echo $((n - 1)) >"$FAKE_DIR/opens"; exit 5
    fi
    exit "$FAKE_GATE";;
  "gate check --pr "*) echo "Open merge gates:"; echo "  to clear Rollback note: loom evidence add --flag rollback_note"; exit 5;;
  *) echo "unexpected loom $*" >&2; exit 1;;
esac
LOOM
chmod +x "$t/bin/gh" "$t/bin/loom"
export PATH="$t/bin:$PATH" FAKE_LOG="$t/log" FAKE_DIR="$t" MWG_TIMEOUT_SEC=3 MWG_POLL_SEC=1
M="$r/scripts/merge-when-green.sh"
ok() { echo "ok   $1"; }; bad() { echo "FAIL $1" >&2; cat "$t/log" >&2; exit 1; }
chk() { [[ "$2" == "$3" ]] && ok "$1" || bad "$1 (got '$2', want '$3')"; }
mwg() { : >"$t/log"; code=0; "$M" acme/w 42 >"$t/out" 2>"$t/err" || code=$?; }

FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=5 mwg
chk "a gate still open at the timeout exits 5" "$code" 5
chk "an open gate does not merge" "$(grep -c 'gh pr merge' "$t/log" || true)" 0
grep -q 'merge gate is open' "$t/err" && ok "says the gate is open" || bad "gate message"
grep -q 'to clear Rollback note: loom evidence add' "$t/err" && ok "names the failing check and its command" || bad "no remedy: $(cat "$t/err")"
chk "prints the same reasons once" "$(grep -c 'merge gate is open' "$t/err")" 1
chk "waits and checks again" "$(( $(grep -c 'loom --json gate check' "$t/log") > 1 ))" 1

# CER-308 (Sora 4): an open gate is waited on, not an exit: it merges once the gate passes.
echo 2 >"$t/opens"
# A long timeout: it merges as soon as the gate passes, so a loaded machine can't make it time out first.
FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 MWG_TIMEOUT_SEC=60 mwg
rm -f "$t/opens"
chk "a gate that passes while waiting merges" "$code" 0
chk "after waiting" "$(grep -c 'gh pr merge' "$t/log")" 1

FAKE_OWN=false FAKE_AUTHOR=cy FAKE_GATE=0 mwg
chk "another author's PR exits 4" "$code" 4
chk "another author's PR is not merged" "$(grep -c 'gh pr merge' "$t/log" || true)" 0
grep -q 'written by cy: read-only' "$t/err" && ok "names the author" || bad "author message"

FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 mwg
chk "a passed gate merges" "$code" 0
chk "merges once" "$(grep -c 'gh pr merge' "$t/log")" 1
chk "the gate is checked again just before the merge" "$(grep -c 'loom --json gate check --pr https://github.com/acme/w/pull/42 --before merge' "$t/log")" 2
chk "the merge is recorded after it" "$(grep -n '' "$t/log" | grep -E 'gh pr merge|loom sync gh --pr https' | tail -1 | cut -d' ' -f2-4)" "sync gh --pr"
grep -q 'Linear issue' "$t/out" && bad "still prints the Linear line" || ok "no Linear line"
grep -q 'Merged acme/w#42 into release as m3rg3d.' "$t/out" && ok "prints the merge" || bad "merge line"

FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 FAKE_WORK=null mwg
chk "a PR without a work item exits 5" "$code" 5
chk "and is not merged" "$(grep -c 'gh pr merge' "$t/log" || true)" 0
grep -q 'no loom work item' "$t/err" && ok "says to link a work item" || bad "no-work message"

FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=5 FAKE_CLAIM=s-other mwg
chk "another session's PR exits 5" "$code" 5
chk "another session's PR is not merged" "$(grep -c 'gh pr merge' "$t/log" || true)" 0
grep -q 'another live session, s-other (landing navbar)' "$t/err" && ok "names the claiming session" || bad "claim message: $(cat "$t/err")"

FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=1 mwg
chk "a failing gate check exits 1" "$code" 1

rm "$t/bin/loom"; : >"$t/log"; code=0
PATH="$t/bin:/usr/bin:/bin" "$M" acme/w 42 >/dev/null 2>"$t/err" || code=$?
chk "loom missing exits 1" "$code" 1
grep -q "loom is required" "$t/err" && ok "says loom is required" || bad "loom message: $(cat "$t/err")"
echo "all passed"
