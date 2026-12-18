#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
merge-when-green.sh OWNER/REPO PR [GITHUB_ISSUE_URL] [--no-ci] [--ignore-check NAME]... [--keep-branch] [--owner-skip-ci]

Merges PR (merge commit) only when every check passed on a head that contains the current base head.
  - A PR behind its base gets its branch updated, then the checks are awaited again.
  - The base is compared again just before merging, but only branch protection's "Require branches to be
    up to date before merging" makes that atomic.
  - Refuses a PR another author wrote (exit 4): theirs are read-only here.
  - Refuses a PR another live Claude Code session claims (exit 5): it pushed the branch or created the PR. The
    owner releases the claim with `loom session release pr URL`.
  - Runs `loom sync gh --pr` and `loom gate check --before merge` first and again just before merging, and merges
    only the head loom synced for that check (--match-head-commit); a head or base that moved is read again. Nobody
    approves a merge: while the PR is not ready (its review, checks or council checks on the head) it waits, printing
    what is missing and the command that clears each whenever that changes; exits 5 when it is still not ready at the
    timeout, when the PR has no loom work item, or at once when the caller may not merge it (an agent on a PR the
    owner merges: `merge.agent_repos`, or `loom pr merge --relayed --context` with the owner's words). After the
    merge, `loom sync gh --pr` records it (`pr.merged`, once: the minute sync reuses its dedupe key).
  - GITHUB_ISSUE_URL (work still tracked in a GitHub issue): after the merge,
    closes that GitHub issue if it is still open.
  - No checks on the PR: exits 3 unless --no-ci is given (run the repo's local checks first). --no-ci, like an early
    merge, is the owner's own: loom refuses either from an agent, which merges only on green CI, and judges them
    against the checks as its last sync read them (an early merge covers only the failed checks it named).
  - --ignore-check NAME: a known-unrelated check that is neither awaited nor blocking (repeatable).
  - --owner-skip-ci: the owner asked to merge before CI finishes. While checks run (or failed), asks the owner once
    per head through loom (`loom gate skip-ci`: "Merge now" / "Wait for CI") and waits on the answer. On the owner's
    own "Merge now" it merges without waiting for checks still running; a failed check still blocks unless the
    question named it. "Wait for CI" waits for the checks as usual. The early merge is recorded on the item.
  - After the merge, deletes the PR's branch, unless --keep-branch is given or the branch is long-lived: main,
    master, release, patch-release, develop, release/*, hotfix/*, the default branch, a protected branch, a
    fork's branch, or the base of another open PR. The reason a branch is kept is printed.
  - Gives up after MWG_TIMEOUT_MIN minutes (default 90, or MWG_TIMEOUT_SEC seconds); re-run to keep waiting.
    Polls every MWG_POLL_SEC seconds (default 30).
Safe to re-run: an already merged PR exits 0 after finishing any missing branch delete or issue close.
Exit codes: 0 merged · 1 failing check, conflict, blocked, draft, closed, timeout, gh/API or loom error
  · 2 bad arguments · 3 no CI without --no-ci · 4 another author's PR · 5 not ready at the timeout, or not
  the caller's to merge.
Needs gh, jq and loom.
EOF
}

bad_usage() { echo "$1" >&2; usage >&2; exit 2; }

repo='' pr='' issue='' no_ci=false keep_branch=false owner_skip=false ignored=()
while (( $# )); do
  case "$1" in
    -h|--help|help) usage; exit 0;;
    --no-ci) no_ci=true;;
    --keep-branch) keep_branch=true;;
    --owner-skip-ci) owner_skip=true;;
    --ignore-check) [[ $# -ge 2 ]] || bad_usage '--ignore-check needs a check name'; ignored+=("$2"); shift;;
    -*) bad_usage "Unknown option: $1";;
    *) if [[ -z "$repo" ]]; then repo="$1"; elif [[ -z "$pr" ]]; then pr="$1"; elif [[ -z "$issue" ]]; then issue="$1"
       else bad_usage "Unexpected argument: $1"; fi;;
  esac
  shift
done
[[ "$repo" =~ ^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$ ]] || bad_usage "Not OWNER/REPO: $repo"
[[ "$pr" =~ ^[0-9]+$ ]] || bad_usage "Not a PR number: $pr"
[[ -z "$issue" || "$issue" =~ ^https://github\.com/[A-Za-z0-9._-]+/[A-Za-z0-9._-]+/issues/[0-9]+$ ]] || bad_usage "Not a GitHub issue URL: $issue"
command -v jq >/dev/null || { echo 'jq is required' >&2; exit 1; }
command -v loom >/dev/null || { echo 'loom is required (make -C loom install)' >&2; exit 1; }
url="https://github.com/$repo/pull/$pr"
ignored_json="$(printf '%s\n' ${ignored[@]+"${ignored[@]}"} | jq -R . | jq -sc 'map(select(. != ""))')"

# Some repos allow only squash or rebase, so a fixed --merge is refused there.
merge_method() {
  local allowed
  allowed=$(gh api "repos/$repo" -q '[.allow_merge_commit, .allow_squash_merge, .allow_rebase_merge] | @tsv' 2>/dev/null) \
    || { echo "--merge"; return; }
  read -r merge squash rebase <<<"$allowed"
  if [[ "$merge" == true ]]; then echo "--merge"
  elif [[ "$squash" == true ]]; then echo "--squash"
  elif [[ "$rebase" == true ]]; then echo "--rebase"
  else echo "--merge"; fi
}

# A failed delete only warns: the merge already happened, and a re-run tries again.
delete_branch() {
  local branch=$1 fork=$2 merged_head=$3 default path tip based
  $keep_branch && { echo "Keeping branch $branch (--keep-branch)."; return; }
  [[ "$fork" == false ]] || { echo "Keeping branch $branch: it is in a fork."; return; }
  case "$branch" in
    main|master|release|patch-release|develop|release/*|hotfix/*) echo "Keeping branch $branch: long-lived."; return;;
  esac
  if ! default="$(gh repo view "$repo" --json defaultBranchRef --jq .defaultBranchRef.name)" || [[ -z "$default" ]]; then
    echo "Keeping branch $branch: could not read the default branch; re-run to try again." >&2; return
  fi
  [[ "$branch" != "$default" ]] || { echo "Keeping branch $branch: the default branch."; return; }
  # Each path segment is escaped, so a name such as release#fix cannot address another ref.
  path="$(jq -rn --arg b "$branch" '$b | split("/") | map(@uri) | join("/")')"
  if [[ "$(gh api "repos/$repo/branches/$path" --jq .protected 2>/dev/null || echo unknown)" != false ]]; then
    echo "Keeping branch $branch: protected, already gone, or unreadable."; return
  fi
  if ! based="$(gh pr list -R "$repo" --state open --base "$branch" --json number --jq '.[].number')"; then
    echo "Keeping branch $branch: could not list PRs based on it; re-run to try again." >&2; return
  fi
  [[ -z "$based" ]] || { echo "Keeping branch $branch: another open PR is based on it."; return; }
  # A branch that moved since the merge holds new work.
  tip="$(gh api "repos/$repo/git/ref/heads/$path" --jq .object.sha 2>/dev/null || true)"
  [[ "$tip" == "$merged_head" ]] || { echo "Keeping branch $branch: its tip is not the merged head."; return; }
  if gh api -X DELETE "repos/$repo/git/refs/heads/$path" >/dev/null 2>&1; then
    echo "Deleted branch $branch."
  else
    echo "Could not delete branch $branch; re-run to try again." >&2
  fi
}

# The other author's check, the readiness and who may merge all live in loom.
gate() {
  local synced own synced_head synced_base code=0
  stale_head=false
  synced="$(loom --json sync gh --pr "$url")" || { echo "loom sync gh --pr $url failed; not merging." >&2; exit 1; }
  # The readiness loom checks is for the head it just synced: one other than the head this loop checked (a push in
  # between) is never merged; the loop reads the PR again instead.
  synced_head="$(jq -r '.pr.head_sha // empty' <<<"$synced")"
  if [[ "$synced_head" != "$head" ]]; then
    echo "$repo#$pr moved (loom synced ${synced_head:-no head}, this check read $head); reading it again." >&2
    stale_head=true
    return
  fi
  # Likewise its base: checks read against one base are never taken for a PR since moved onto another.
  synced_base="$(jq -r '.pr.base // empty' <<<"$synced")"
  if [[ "$synced_base" != "$base" ]]; then
    echo "$repo#$pr changed base (loom synced ${synced_base:-no base}, this check read $base); reading it again." >&2
    stale_head=true
    return
  fi
  scope_checks "$synced"
  own="$(jq -r '.pr.own' <<<"$synced")"
  [[ "$own" == true ]] || { echo "$repo#$pr was written by $(jq -r '.pr.author_id // "someone else"' <<<"$synced"): read-only here; not merging." >&2; exit 4; }
  # The council's checks read the work item, so a PR without one can't be judged ready.
  [[ -n "$(jq -r '.pr.work_id // empty' <<<"$synced")" ]] || {
    echo "$repo#$pr has no loom work item, so its checks can't be read; link one (a cer-n-... branch or a 'Work: CER-n' line in the PR body); not merging." >&2
    exit 5
  }
  # One read: loom judges exactly the head and base this merge pins, against the checks as this sync read them. Only
  # the owner's own merge may go without green CI: --no-ci where none ran, or his "Merge now" over checks still
  # running and the failed ones his question named; loom refuses an agent's.
  local waived=()
  if $no_ci; then waived+=(--no-ci); fi
  if $skip_ok; then
    waived+=(--early)
    while IFS= read -r n; do [[ -z "$n" ]] || waived+=(--accept-failed "$n"); done <<<"$skip_named"
  fi
  checked="$(loom --json gate check --pr "$url" --before merge --head "$head" --base "$base" ${waived[@]+"${waived[@]}"})" || code=$?
  case "$code" in
    0) gate_open=false;;
    5)
      claimed="$(jq -r '.claimed_by // empty | "\(.session_id)\(if .session_name then " (\(.session_name))" else "" end)"' <<<"$checked" 2>/dev/null || true)"
      if [[ -n "$claimed" ]]; then
        echo "$repo#$pr belongs to another live session, $claimed; not merging. The owner can release it: loom session release pr $url" >&2
        exit 5
      fi
      refused="$(jq -r '.refused // empty' <<<"$checked" 2>/dev/null || true)"
      if [[ -n "$refused" ]]; then
        echo "$repo#$pr is not yours to merge: $refused" >&2
        exit 5
      fi
      gate_open=true
      why="$(jq -r '.ready.missing // [] | map("  " + .) | join("\n")' <<<"$checked" 2>/dev/null || true)"
      if [[ "$why" != "$shown_gate" ]]; then
        printf '%s#%s is not ready to merge yet; waiting for:\n%s\n' "$repo" "$pr" "$why" >&2
        shown_gate="$why"
      fi;;
    *) echo "loom gate check failed ($code); not merging." >&2; exit 1;;
  esac
}

finish() {
  local info base sha branch fork merged_head
  info="$(gh pr view "$pr" -R "$repo" --json baseRefName,mergeCommit,headRefName,headRefOid,isCrossRepository \
    --jq '"\(.baseRefName) \(.mergeCommit.oid) \(.isCrossRepository) \(.headRefOid) \(.headRefName)"')"
  read -r base sha fork merged_head branch <<<"$info"
  delete_branch "$branch" "$fork" "$merged_head"
  loom sync gh --pr "$url" >/dev/null || echo "loom could not record the merge yet; the next sync will." >&2
  if [[ -z "$issue" ]]; then
    echo "Merged $repo#$pr into $base as $sha."
    return
  fi
  if [[ "$(gh issue view "$issue" --json state --jq .state)" == OPEN ]]; then
    gh issue close "$issue" -c "Merged in $repo#$pr ($sha) into $base." >/dev/null
  fi
  echo "Merged $repo#$pr into $base as $sha; $issue is closed."
}

# Filter external-ref checks by their links, never by a possibly shared job name.
scope_checks() {
  scoped_head="$(jq -r '.pr.head_sha // empty' <<<"$1")"
  unrelated_check_urls="$(jq -c '.pr.detail.unrelated_check_urls // []' <<<"$1")"
}

# The checks as gh reports them (a JSON array; [] for none).
# A failed check as the owner's early-merge question names it, and loom's gate matches it: its name and its own link
# (GitHub lets two checks share a name, never a link).
check_id='def id: if (.link // "") == "" then .name else "\(.name) (\(.link))" end;'

read_checks() {
  checks="$(gh pr checks "$pr" -R "$repo" --json name,bucket,link 2>&1)" || true
  if [[ "$checks" == *'no checks reported'* ]]; then
    checks='[]'
  elif ! jq -e 'type == "array"' <<<"$checks" >/dev/null 2>&1; then
    echo "gh pr checks failed: $checks" >&2; exit 1
  fi
  if [[ "$scoped_head" == "$head" && "$unrelated_check_urls" != '[]' ]]; then
    checks="$(jq -c --argjson urls "$unrelated_check_urls" 'map(select(.link as $link | $urls | index($link) | not))' <<<"$checks")"
  fi
}

# CER-728: while checks run or failed, the owner's answer to merging this head early. Sets skip_ok on their
# "Merge now"; turns the skip off on "Wait for CI"; asked_open while they haven't answered.
ask_skip() {
  local blocking pending failed args=() out code=0 id
  asked_open=false
  read_checks
  blocking="$(jq -c --argjson ig "$ignored_json" 'map(select(.name as $n | $ig | index($n) | not))' <<<"$checks")"
  pending="$(jq -r '.[] | select(.bucket == "pending") | .name' <<<"$blocking" | sort -u)"
  failed="$(jq -r "$check_id"' .[] | select(.bucket == "fail" or .bucket == "cancel") | id' <<<"$blocking" | sort -u)"
  [[ -n "$pending$failed" ]] || return 0
  while IFS= read -r n; do [[ -z "$n" ]] || args+=(--pending "$n"); done <<<"$pending"
  while IFS= read -r n; do [[ -z "$n" ]] || args+=(--failed "$n"); done <<<"$failed"
  out="$(loom --json gate skip-ci --pr "$url" --head "$head" "${args[@]}")" || code=$?
  id="$(jq -r '.decision // empty' <<<"$out" 2>/dev/null || true)"
  case "$code" in
    0) skip_ok=true skip_head="$head"
       skip_named="$(jq -r '.asked.failed[]?' <<<"$out")"
       echo "The owner chose to merge $repo#$pr before CI finishes ($id).";;
    3) owner_skip=false
       echo "The owner chose to wait for CI ($id); waiting for the checks.";;
    5) asked_open=true
       [[ "$shown_ask" == "$id" ]] || { echo "Asked the owner whether to merge $repo#$pr before CI finishes ($id); waiting for the answer." >&2; shown_ask="$id"; };;
    *) echo "loom gate skip-ci failed ($code); not merging." >&2; exit 1;;
  esac
}

check_behind() {
  behind="$(gh api "repos/$repo/compare/$base...$head" --jq .behind_by)"
  [[ "$behind" =~ ^[0-9]+$ ]] || { echo "Could not compare $head with $base; not merging." >&2; exit 1; }
}

gated=false gate_open=false stale_head=false shown_gate='' shown_notice=''
skip_ok=false skip_head='' skip_named='' asked_open=false shown_ask=''
scoped_head='' unrelated_check_urls='[]'
poll="${MWG_POLL_SEC:-30}"
deadline=$(( $(date +%s) + ${MWG_TIMEOUT_SEC:-$(( ${MWG_TIMEOUT_MIN:-90} * 60 ))} ))
while (( $(date +%s) < deadline )); do
  info="$(gh pr view "$pr" -R "$repo" --json state,isDraft,mergeStateStatus,baseRefName,headRefOid \
    --jq '"\(.state) \(.isDraft) \(.mergeStateStatus) \(.baseRefName) \(.headRefOid)"')"
  read -r state draft ms base head <<<"$info"
  case "$state" in
    MERGED) echo "$repo#$pr is already merged."; finish; exit 0;;
    CLOSED) echo "$repo#$pr is closed without merging." >&2; exit 1;;
  esac
  [[ "$draft" == false ]] || { echo "$repo#$pr is a draft; not merging." >&2; exit 1; }
  [[ "$skip_head" == "$head" ]] || skip_ok=false
  if $owner_skip && ! $skip_ok; then
    synced_for_ci="$(loom --json sync gh --pr "$url")" || { echo "loom sync gh --pr $url failed; not merging." >&2; exit 1; }
    scope_checks "$synced_for_ci"
    ask_skip
    if $asked_open; then sleep "$poll"; continue; fi
    $skip_ok && gated=false
  fi
  if ! $gated || $gate_open; then
    gate
    if $stale_head; then sleep 5; continue; fi
    gated=true
  fi
  if $gate_open; then sleep "$poll"; continue; fi

  check_behind
  if (( behind > 0 )); then
    echo "Behind $base; updating the branch and waiting for checks on the new head."
    gh pr update-branch "$pr" -R "$repo" >/dev/null || { echo "Could not update $repo#$pr from $base (a conflict?); not merging." >&2; exit 1; }
    sleep "$poll"; continue
  fi

  read_checks
  if [[ "$checks" == '[]' ]]; then
    # Checks register within seconds of a push; give a fresh head three minutes before calling it "no CI".
    pushed="$(gh api "repos/$repo/commits/$head" --jq .commit.committer.date)"
    if (( $(date +%s) - $(date -j -u -f '%Y-%m-%dT%H:%M:%SZ' "$pushed" +%s 2>/dev/null || date -u -d "$pushed" +%s) < 180 )); then
      sleep 30; continue
    fi
    echo "No CI on this PR."
    $no_ci || { echo "Run the repo's local checks, then re-run with --no-ci." >&2; exit 3; }
  else
    notice="$(jq -r --argjson ig "$ignored_json" '.[] | select(.name as $n | $ig | index($n)) | select(.bucket == "fail" or .bucket == "cancel")
      | "Ignoring \(.bucket)ed check: \(.name)"' <<<"$checks" | sort -u)"
    [[ -z "$notice" || "$notice" == "$shown_notice" ]] || { echo "$notice"; shown_notice="$notice"; }
    blocking="$(jq -c --argjson ig "$ignored_json" 'map(select(.name as $n | $ig | index($n) | not))' <<<"$checks")"
    failed="$(jq -r "$check_id"' .[] | select(.bucket == "fail" or .bucket == "cancel") | id' <<<"$blocking" | sort -u)"
    if $skip_ok; then
      failed="$(comm -23 <(printf '%s\n' "$failed" | sed '/^$/d') <(printf '%s\n' "$skip_named" | sed '/^$/d' | sort -u))"
    fi
    if [[ -n "$failed" ]]; then
      printf 'Failing checks, not merging:\n%s\n' "$failed" >&2; exit 1
    fi
    if ! $skip_ok && jq -e 'any(.[]; .bucket == "pending")' <<<"$blocking" >/dev/null; then sleep 30; continue; fi
  fi

  case "$ms" in
    CLEAN|HAS_HOOKS|UNSTABLE) ;;
    UNKNOWN|BEHIND) sleep 15; continue;;
    *) echo "Merge state is $ms (conflict, missing review or required check); not merging." >&2; exit 1;;
  esac
  check_behind
  (( behind == 0 )) || continue
  gate
  if $stale_head || $gate_open; then sleep "$poll"; continue; fi
  # CER-654, the base race: the base can still move between check_behind above and this merge. --match-head-commit
  # pins only the PR's head, not its base; GitHub then merges the head into the newer base, unchecked against it.
  # Only branch protection's "Require branches to be up to date before merging" closes that window (GitHub refuses
  # the merge while the PR is behind); without it a base push in these few seconds lands untested beside this PR.
  gh pr merge "$pr" -R "$repo" "$(merge_method)" --match-head-commit "$head" >/dev/null
  if $skip_ok; then
    loom gate skip-ci --pr "$url" --head "$head" --merged >/dev/null \
      || echo "Could not record the early merge on the item; record it: loom gate skip-ci --pr $url --head $head --merged" >&2
  fi
  finish; exit 0
done
if $gate_open; then
  echo "$repo#$pr is still not ready at the timeout; not merging. Re-run to keep waiting." >&2
  exit 5
fi
echo "Timed out waiting for $repo#$pr; re-run to keep waiting." >&2
exit 1
