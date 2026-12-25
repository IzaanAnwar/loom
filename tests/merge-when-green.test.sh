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
  "pr view"*"state,isDraft"*) echo "${FAKE_STATE:-OPEN} false CLEAN release abc123";;
  "pr view"*"--json headRefName --jq"*) echo item-131-alerts;;
  "api repos/acme/w -q"*) [[ -n "${FAKE_METHODS:-}" ]] || exit 1; printf '%s\n' "$FAKE_METHODS";;
  "api repos/"*"/compare/release..."*"--jq .status") echo "${FAKE_BASE_COMPARE:-diverged}";;
  "api repos/"*"/compare/"*"--jq .status") echo "${FAKE_COMPARE:-diverged}";;
  "api repos/"*"/compare/"*) echo "${FAKE_BEHIND:-0}";;
  "api repos/"*"/commits/m3rg3d --jq"*) echo "${FAKE_PARENTS:-p4r3nt abc123}";;
  "api repos/"*"/commits/"*) echo 2020-01-01T00:00:00Z;;
  "api --paginate repos/acme/w/pulls?state=open&per_page=100"*) printf '%s' "${FAKE_OPEN:-}";;
  "api graphql"*) echo "${FAKE_LATER:-false false}";;
  "pr view"*"state,mergeCommit"*)
    # FAKE_MERGED_LATE: GitHub shows the merge only from that many reads on.
    if [[ -f "$FAKE_DIR/late" ]]; then
      n="$(cat "$FAKE_DIR/late")"; echo $((n - 1)) >"$FAKE_DIR/late"; (( n <= 1 )) || { echo "OPEN "; exit 0; }
    fi
    echo "${FAKE_MERGED:-MERGED m3rg3d}";;
  "api --paginate repos/acme/w/issues/42/comments"*) echo "${FAKE_COMMENTS:-[]}";;
  "pr checks"*) green='[{"name":"build","bucket":"pass"}]'; echo "${FAKE_CHECKS:-$green}";;
  "pr merge"*) echo merged;;
  "pr comment"*) ;;
  "pr view"*"baseRefName,mergeCommit"*) echo "release m3rg3d false abc123 item-131-alerts";;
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
  "--json sync gh --pr "*)
    # FAKE_BUSY: the database stays busy (exit 75) for that many syncs.
    if [[ -f "$FAKE_DIR/busy" ]]; then
      n="$(cat "$FAKE_DIR/busy")"; if (( n > 0 )); then echo $((n - 1)) >"$FAKE_DIR/busy"; exit 75; fi
    fi
    proof=null
    [[ -z "${FAKE_PROOF:-}" ]] || proof="{\"summary\":\"$FAKE_PROOF\"}"
    echo "{\"pr\":{\"own\":$FAKE_OWN,\"author_id\":\"$FAKE_AUTHOR\",\"work_id\":${FAKE_WORK:-\"ITEM-7\"},\"head_sha\":\"abc123\",\"base\":\"release\"},\"merged_on_local_proof\":$proof}";;
  "sync gh --pr "*) ;;
  "--json gate check --pr "*)
    # FAKE_GATE_BUSY: that many gate checks pass, then one finds the database busy (exit 75).
    if [[ -f "$FAKE_DIR/gate_busy" ]]; then
      n="$(cat "$FAKE_DIR/gate_busy")"; if (( n == 0 )); then rm -f "$FAKE_DIR/gate_busy"; exit 75; fi
      echo $((n - 1)) >"$FAKE_DIR/gate_busy"
    fi
    if [[ -n "${FAKE_CLAIM:-}" ]]; then echo "{\"ok\":false,\"claimed_by\":{\"session_id\":\"$FAKE_CLAIM\",\"session_name\":\"landing navbar\"}}"
    elif [[ -n "${FAKE_REFUSED:-}" ]]; then echo "{\"ok\":false,\"refused\":\"$FAKE_REFUSED\"}"
    elif [[ "$FAKE_GATE" == 5 || -f "$FAKE_DIR/opens" ]]; then
      echo '{"ok":false,"ready":{"ready":false,"missing":["Rollback note: no evidence flagged rollback_note; to clear: loom evidence add --flag rollback_note"]}}'
    elif [[ -n "${FAKE_PROOF:-}" ]]; then
      refused='[{"name":"build","url":"https://ci.example/job/1"},{"name":"lint","url":"https://ci.example/job/2"}]'
      echo "{\"ok\":true,\"ready\":{\"ready\":true,\"missing\":[],\"local_proof\":{\"summary\":\"$FAKE_PROOF\",\"refused\":$refused}}}"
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
mwg() { : >"$t/log"; code=0; "$M" acme/w 42 >"$t/out" 2>"$t/err" || code=$?; [[ -z "${DBG:-}" ]] || cat "$t/err" >&2; }

echo 2 >"$t/busy"
MWG_BUSY_PAUSE_SEC=0 FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 mwg
rm -f "$t/busy"
chk "a busy database is asked again, then the PR merges" "$code" 0
chk "two busy syncs, then the usual three" "$(grep -c 'loom --json sync gh --pr' "$t/log")" 5
grep -q "database is busy (loom sync gh); asking again" "$t/err" && ok "says the database is busy" || bad "busy message: $(cat "$t/err")"

echo 1 >"$t/gate_busy"
MWG_BUSY_PAUSE_SEC=0 FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 mwg
rm -f "$t/gate_busy"
chk "a busy gate check just before the merge is asked again, then the PR merges" "$code" 0
grep -q "database is busy (loom gate check); asking again" "$t/err" && ok "says the gate check found it busy" || bad "busy gate message: $(cat "$t/err")"
chk "it merges once" "$(grep -c 'gh pr merge' "$t/log")" 1
last_gate="$(grep -n 'loom --json gate check' "$t/log" | tail -1 | cut -d: -f1)"
merge_at="$(grep -n 'gh pr merge' "$t/log" | cut -d: -f1)"
chk "the merge follows a gate check that passed" "$(( last_gate < merge_at ))" 1
chk "the busy check is made again before the merge" "$(grep -c 'loom --json gate check' "$t/log")" 3

echo 99 >"$t/busy"
MWG_BUSY_PAUSE_SEC=0 MWG_BUSY_TRIES=2 FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 mwg
rm -f "$t/busy"
chk "a database busy past the retries gives up" "$code" 1
chk "it never merges while busy" "$(grep -c 'gh pr merge' "$t/log" || true)" 0
grep -q "stayed busy through 2 retries" "$t/err" && ok "says it gave up on a busy database" || bad "give-up message: $(cat "$t/err")"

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

# LOOM-308 (Sora 4): a PR not ready yet is waited on, not an exit: it merges once it is ready.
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
chk "the merge is recorded after it" "$(grep -E 'gh pr merge|sync gh --pr https' "$t/log" | tail -1 | cut -d' ' -f2-5)" "--json sync gh --pr"
chk "once" "$(sed -n '/gh pr merge/,$p' "$t/log" | grep -c 'sync gh --pr https')" 1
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

# LOOM-918: GitHub refused every job (billing). Without loom's local proof the red checks stop the merge; with it, the
# PR merges over exactly the jobs loom names as refused and says on the PR which checks ran where.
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
proved() { FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 FAKE_PROOF="Merged on local proof: cargo test passed" "$@"; }
ran_red='[{"name":"build","bucket":"fail","link":"https://ci.example/job/1"},{"name":"test","bucket":"fail","link":"https://ci.example/run/7"}]'
FAKE_CHECKS="$ran_red" proved mwg
chk "a failed check loom didn't name as refused still exits 1" "$code" 1
chk "and is not merged" "$(grep -c 'gh pr merge' "$t/log" || true)" 0
grep -q 'test (https://ci.example/run/7)' "$t/err" && ok "names the check that ran and failed" || bad "$(cat "$t/err")"
same_name='[{"name":"build","bucket":"fail","link":"https://ci.example/run/9"}]'
FAKE_CHECKS="$same_name" proved mwg
chk "a refused job's name on another check's link is no waiver" "$code" 1
FAKE_CHECKS='[]' proved mwg
chk "no CI at all is no refusal: exits 3 without --no-ci" "$code" 3
chk "and is not merged" "$(grep -c 'gh pr merge' "$t/log" || true)" 0

# A merge on local proof happens at once, by the method asked: never through a merge queue or auto-merge.
FAKE_CHECKS="$refused" FAKE_LATER='true false' proved mwg
chk "a base with a merge queue exits 1 on local proof" "$code" 1
chk "and is not merged" "$(grep -c 'gh pr merge' "$t/log" || true)" 0
grep -q 'merge queue' "$t/err" && ok "says the queue is why" || bad "queue message: $(cat "$t/err")"
FAKE_CHECKS="$refused" FAKE_LATER='false true' proved mwg
chk "a PR with auto-merge on exits 1 on local proof" "$code" 1
grep -q 'auto-merge' "$t/err" && ok "says auto-merge is why" || bad "auto-merge message: $(cat "$t/err")"
FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 FAKE_MERGED='OPEN ' mwg
chk "a merge GitHub only queued exits 1" "$code" 1
grep -q 'has not merged' "$t/err" && ok "says GitHub has not merged it" || bad "queued message: $(cat "$t/err")"
chk "and nothing is recorded as merged" "$(sed -n '/gh pr merge/,$p' "$t/log" | grep -c 'sync gh --pr https' || true)" 0
FAKE_CHECKS="$refused" FAKE_PARENTS='p4r3nt' proved mwg
chk "a merge commit GitHub made otherwise exits 1" "$code" 1
grep -q 'not with --merge as asked' "$t/err" && ok "says how it merged" || bad "method message: $(cat "$t/err")"
chk "and posts no proof" "$(grep -c 'gh pr comment' "$t/log" || true)" 0

# Behind its base on local proof: updating the branch makes a new head that needs its own proof and review, so it stops.
FAKE_CHECKS="$refused" FAKE_BEHIND=1 proved mwg
chk "a PR behind its base on local proof exits 1" "$code" 1
chk "without updating the branch" "$(grep -c 'gh pr update-branch' "$t/log" || true)" 0
grep -q 'behind release: update it, then prove and review the new head' "$t/err" && ok "says what the new head needs" \
  || bad "behind message: $(cat "$t/err")"

# GitHub may show the merge a moment late: the script reads again, then finishes and says which checks ran where.
echo 2 >"$t/late"
FAKE_CHECKS="$refused" proved mwg
rm -f "$t/late"
chk "a merge GitHub shows late still finishes" "$code" 0
chk "and says on the PR which checks ran where" "$(grep -c 'gh pr comment 42 -R acme/w --body Merged on local proof' "$t/log")" 1
# A re-run on the merged PR says it, from loom's record of the proof the merge stood on, unless the PR already does.
FAKE_STATE=MERGED proved mwg
chk "a re-run on a PR merged on local proof exits 0" "$code" 0
chk "and says which checks ran where" "$(grep -c 'gh pr comment 42 -R acme/w --body Merged on local proof' "$t/log")" 1
FAKE_STATE=MERGED FAKE_COMMENTS='["Merged on local proof: cargo test passed"]' proved mwg
chk "but not twice" "$(grep -c 'gh pr comment' "$t/log" || true)" 0

# A stacked PR is never squashed or rebased: both rewrite the commits the next PR builds on.
FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 FAKE_METHODS=$'true\ttrue\ttrue' FAKE_OPEN=$'43 def456 item-131-alerts\n' mwg
chk "a stacked PR merges" "$code" 0
grep -q 'gh pr merge 42 -R acme/w --merge --match-head-commit abc123' "$t/log" && ok "with a merge commit" || bad "not --merge"
FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 FAKE_METHODS=$'false\ttrue\ttrue' FAKE_OPEN=$'43 def456 item-131-alerts\n' mwg
chk "a PR another is based on, in a repo without merge commits, exits 1" "$code" 1
chk "and is never squashed" "$(grep -c 'gh pr merge' "$t/log" || true)" 0
grep -q 'in a stack with another open PR' "$t/err" && ok "says why" || bad "stack message: $(cat "$t/err")"
grep -q 'gh api --paginate repos/acme/w/pulls?state=open&per_page=100' "$t/log" && ok "reads every open PR" || bad "not paginated"
FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 FAKE_METHODS=$'false\ttrue\ttrue' FAKE_OPEN=$'43 def456 release\n' FAKE_COMPARE=ahead mwg
chk "a PR whose head another PR contains is stacked too" "$code" 1
FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 FAKE_METHODS=$'false\ttrue\ttrue' FAKE_OPEN=$'43 def456 release\n' FAKE_COMPARE=behind mwg
chk "a PR whose head contains another open PR's head is stacked too" "$code" 1
FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 FAKE_METHODS=$'false\ttrue\ttrue' FAKE_OPEN=$'43 def456 release\n' FAKE_COMPARE=behind FAKE_BASE_COMPARE=behind FAKE_PARENTS=p4r3nt mwg
chk "an open PR whose head the base already has is no stack" "$code" 0
FAKE_OWN=true FAKE_AUTHOR=owner FAKE_GATE=0 FAKE_METHODS=$'false\ttrue\ttrue' FAKE_OPEN=$'43 def456 release\n' FAKE_PARENTS=p4r3nt mwg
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
