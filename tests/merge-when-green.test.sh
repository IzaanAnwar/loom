#!/usr/bin/env bash
# Run: tests/merge-when-green.test.sh (a fake gh stands for GitHub and a fake loom for the merge check; nothing is written to GitHub)
set -euo pipefail
r="$(cd "$(dirname "$0")/.." && pwd)"
t="$(mktemp -d)"; trap 'rm -rf "$t"' EXIT
mkdir -p "$t/bin"
cat >"$t/bin/gh" <<'GH'
#!/usr/bin/env bash
echo "gh $*" >>"$FAKE_LOG"
case "$*" in
  "pr view"*"state,isDraft"*) echo "OPEN false CLEAN release abc123";;
  "pr view"*"--json headRefName --jq"*) echo cer-131-alerts;;
  "api repos/acme/w -q"*) [[ -n "${FAKE_METHODS:-}" ]] || exit 1; printf '%s\n' "$FAKE_METHODS";;
  "api repos/"*"/compare/"*"--jq .status") echo "${FAKE_COMPARE:-diverged}";;
  "api repos/"*"/compare/"*) echo 0;;
  "api repos/"*"/commits/"*) echo 2020-01-01T00:00:00Z;;
  "pr checks"*) green='[{"name":"build","bucket":"pass"}]'; echo "${FAKE_CHECKS:-$green}";;
  "pr merge"*) echo merged;;
  "pr comment"*) ;;
  "pr list"*"headRefOid,baseRefName"*) printf '%s' "${FAKE_OPEN:-}";;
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
  "--json sync gh --pr "*) echo "{\"pr\":{\"own\":$FAKE_OWN,\"author_id\":\"$FAKE_AUTHOR\",\"work_id\":${FAKE_WORK:-\"CER-7\"},\"head_sha\":\"abc123\",\"base\":\"release\"}}";;
  "sync gh --pr "*) ;;
  "--json gate check --pr "*)
    if [[ -n "${FAKE_CLAIM:-}" ]]; then echo "{\"ok\":false,\"claimed_by\":{\"session_id\":\"$FAKE_CLAIM\",\"session_name\":\"landing navbar\"}}"
    elif [[ -n "${FAKE_REFUSED:-}" ]]; then echo "{\"ok\":false,\"refused\":\"$FAKE_REFUSED\"}"
    elif [[ "$FAKE_GATE" == 5 || -f "$FAKE_DIR/opens" ]]; then
      echo '{"ok":false,"ready":{"ready":false,"missing":["Rollback note: no evidence flagged rollback_note; to clear: loom evidence add --flag rollback_note"]}}'
    elif [[ -n "${FAKE_PROOF:-}" ]]; then
      echo "{\"ok\":true,\"ready\":{\"ready\":true,\"missing\":[],\"local_proof\":{\"summary\":\"$FAKE_PROOF\"}}}"
    else echo '{"ok":true}'; fi
    # FAKE_OPENS: not ready for that many checks, then ready.
    if [[ -f "$FAKE_DIR/opens" ]]; then
      n="$(cat "$FAKE_DIR/opens")"; (( n > 0 )) || exit 0; echo $((n - 1)) >"$FAKE_DIR/opens"; exit 5
    fi
    exit "$FAKE_GATE";;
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
chk "a PR still not ready at the timeout exits 5" "$code" 5
chk "a PR not ready does not merge" "$(grep -c 'gh pr merge' "$t/log" || true)" 0
grep -q 'not ready to merge yet' "$t/err" && ok "says it is not ready" || bad "readiness message: $(cat "$t/err")"
grep -q 'Rollback note: .*; to clear: loom evidence add' "$t/err" && ok "names the missing check and its command" || bad "no remedy: $(cat "$t/err")"
chk "prints the same reasons once" "$(grep -c 'not ready to merge yet' "$t/err")" 1
chk "waits and checks again" "$(( $(grep -c 'loom --json gate check' "$t/log") > 1 ))" 1

FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=5 FAKE_REFUSED="the owner merges w#42" MWG_TIMEOUT_SEC=60 mwg
chk "a PR the owner merges exits 5 at once" "$code" 5
chk "checked once, never waited on" "$(grep -c 'loom --json gate check' "$t/log")" 1
chk "and is not merged" "$(grep -c 'gh pr merge' "$t/log" || true)" 0
grep -q 'not yours to merge: the owner merges w#42' "$t/err" && ok "says whose merge it is" || bad "refusal message: $(cat "$t/err")"

# CER-308 (Sora 4): a PR not ready yet is waited on, not an exit: it merges once it is ready.
echo 2 >"$t/opens"
# A long timeout: it merges as soon as the gate passes, so a loaded machine can't make it time out first.
FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 MWG_TIMEOUT_SEC=60 mwg
rm -f "$t/opens"
chk "a PR that gets ready while waiting merges" "$code" 0
chk "after waiting" "$(grep -c 'gh pr merge' "$t/log")" 1

FAKE_OWN=false FAKE_AUTHOR=cy FAKE_GATE=0 mwg
chk "another author's PR exits 4" "$code" 4
chk "another author's PR is not merged" "$(grep -c 'gh pr merge' "$t/log" || true)" 0
grep -q 'written by cy: read-only' "$t/err" && ok "names the author" || bad "author message"

FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 mwg
chk "a ready PR merges" "$code" 0
chk "merges once" "$(grep -c 'gh pr merge' "$t/log")" 1
chk "loom judges exactly the head and base it merges" "$(grep -c 'gate check --pr https://github.com/acme/w/pull/42 --before merge --head abc123 --base release' "$t/log")" 2
chk "readiness is checked again just before the merge" "$(grep -c 'loom --json gate check --pr https://github.com/acme/w/pull/42 --before merge' "$t/log")" 2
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
chk "a failing merge check exits 1" "$code" 1

# CER-918: GitHub refused every job (billing). Without loom's local proof the red checks stop the merge; with it, the
# PR merges over them and says on the PR which checks ran where.
refused='[{"name":"build","bucket":"fail","link":"https://ci.example/job/1"},{"name":"lint","bucket":"fail","link":"https://ci.example/job/2"}]'
FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 FAKE_CHECKS="$refused" mwg
chk "refused jobs without local proof exit 1" "$code" 1
chk "and are not merged" "$(grep -c 'gh pr merge' "$t/log" || true)" 0
FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 FAKE_CHECKS="$refused" FAKE_PROOF="Merged on local proof: cargo test passed" mwg
chk "refused jobs with local proof merge" "$code" 0
chk "merges once" "$(grep -c 'gh pr merge' "$t/log")" 1
grep -q 'gh pr comment 42 -R acme/w --body Merged on local proof: cargo test passed' "$t/log" \
  && ok "says on the PR which checks ran where" || bad "no local proof comment"
chk "after the merge" "$(grep -E 'gh pr (merge|comment)' "$t/log" | head -1 | cut -d' ' -f2-3)" "pr merge"
FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 FAKE_CHECKS='[]' FAKE_PROOF="Merged on local proof: no checks" mwg
chk "no CI at all with local proof merges without --no-ci" "$code" 0

# A stacked PR is never squashed or rebased: both rewrite the commits the next PR builds on.
FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 FAKE_METHODS=$'true\ttrue\ttrue' FAKE_OPEN=$'43 def456 cer-131-alerts\n' mwg
chk "a stacked PR merges" "$code" 0
grep -q 'gh pr merge 42 -R acme/w --merge --match-head-commit abc123' "$t/log" && ok "with a merge commit" || bad "not --merge"
FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 FAKE_METHODS=$'false\ttrue\ttrue' FAKE_OPEN=$'43 def456 cer-131-alerts\n' mwg
chk "a PR another is based on, in a repo without merge commits, exits 1" "$code" 1
chk "and is never squashed" "$(grep -c 'gh pr merge' "$t/log" || true)" 0
grep -q 'another open PR built on it' "$t/err" && ok "says why" || bad "stack message: $(cat "$t/err")"
FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 FAKE_METHODS=$'false\ttrue\ttrue' FAKE_OPEN=$'43 def456 release\n' FAKE_COMPARE=ahead mwg
chk "a PR whose head another PR contains is stacked too" "$code" 1
FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 FAKE_METHODS=$'false\ttrue\ttrue' FAKE_OPEN=$'43 def456 release\n' mwg
chk "an unrelated open PR leaves the squash" "$code" 0
grep -q 'gh pr merge 42 -R acme/w --squash' "$t/log" && ok "squashed" || bad "not --squash"

# Why: in real git, a PR stacked on one that was squashed or rebased in conflicts with its own history; after a merge
# commit it merges cleanly.
stack() (
  g="$t/stack-$1"; rm -rf "$g"; mkdir -p "$g"
  git() { command git -C "$g" -c user.name=Test -c user.email=test@example.com -c commit.gpgsign=false "$@"; }
  git init -q -b main; printf 'a\nb\nc\n' >"$g/f"; git add f; git commit -qm base
  git checkout -qb first; printf 'a\nB1\nc\n' >"$g/f"; git commit -qam first
  git checkout -qb second; printf 'a\nB2\nc\n' >"$g/f"; git commit -qam second
  git checkout -q main; echo x >"$g/g"; git add g; git commit -qm "main moves on"
  case "$1" in
    merge) git merge -q --no-ff -m "merge first" first;;
    squash) git merge -q --squash first >/dev/null 2>&1 && git commit -qm "first (squashed)";;
    rebase) git cherry-pick first >/dev/null;;
  esac || { echo "the $1 of first failed"; return; }
  git merge -q --no-ff -m "merge second" second >/dev/null 2>&1 && echo clean || echo conflict
)
chk "a stacked PR after a merge commit merges cleanly" "$(stack merge)" clean
chk "a stacked PR after a squash conflicts" "$(stack squash)" conflict
chk "a stacked PR after a rebase merge conflicts" "$(stack rebase)" conflict

rm "$t/bin/loom"; : >"$t/log"; code=0
PATH="$t/bin:/usr/bin:/bin" "$M" acme/w 42 >/dev/null 2>"$t/err" || code=$?
chk "loom missing exits 1" "$code" 1
grep -q "loom is required" "$t/err" && ok "says loom is required" || bad "loom message: $(cat "$t/err")"
echo "all passed"
