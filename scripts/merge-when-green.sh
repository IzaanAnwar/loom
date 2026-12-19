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
  - No checks on the PR: exits 3 unless --no-ci is given (run the repo's local checks first). --no-ci is the owner's
    own: loom refuses it from an agent.
  - Local proof: where the owner's merge.local_proof_repos allows it and GitHub started none of the PR's CI (jobs it
    put on no runner, or no checks at all), loom's check passes on the repo's [local_proof] checks recorded by
    `loom lock run heavy` on the head's exact tree; the script then merges over those unstarted checks and says on
    the PR which checks ran where. A check that ran and failed still blocks.
  - --ignore-check NAME: a known-unrelated check that is neither awaited nor blocking (repeatable).
  - --owner-skip-ci: the owner's own merge before CI finishes, run by him: it asks nothing and merges over the
    checks still running or failed when loom checks the head it pins. loom refuses it from an agent (exit 5), which
    merges only on green CI.
  - A merge commit when the repo allows one. A PR another open PR builds on (based on its branch, or containing its
    head) is never squashed or rebased: either rewrites its commits, and the next PR then conflicts with its own
    history. Without merge commits such a PR exits 1.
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

# A merge commit keeps the PR's own commits, so a PR built on them still merges cleanly afterwards. Some repos allow only
# squash or rebase, so a fixed --merge is refused there; both rewrite the commits, so a stacked PR never takes them.
merge_method() {
  local allowed merge squash rebase
  allowed=$(gh api "repos/$repo" -q '[.allow_merge_commit, .allow_squash_merge, .allow_rebase_merge] | @tsv' 2>/dev/null) \
    || { echo "--merge"; return; }
  read -r merge squash rebase <<<"$allowed"
  if [[ "$merge" == true ]]; then echo "--merge"; return; fi
  if stacked_on; then
    echo "$repo#$pr has another open PR built on it, and $repo allows no merge commits: a squash or rebase would rewrite the commits that PR builds on; not merging." >&2
    return 1
  fi
  if [[ "$squash" == true ]]; then echo "--squash"
  elif [[ "$rebase" == true ]]; then echo "--rebase"
  else echo "--merge"; fi
}

# Whether another open PR builds on this one: based on its branch, or its head contains this PR's head. A list or
# compare that fails counts as built on, so a stack is never squashed by a lookup that failed.
stacked_on() {
  local branch others number other_head other_base status
  branch="$(gh pr view "$pr" -R "$repo" --json headRefName --jq .headRefName)" || return 0
  others="$(gh pr list -R "$repo" --state open --json number,headRefOid,baseRefName \
    --jq '.[] | "\(.number) \(.headRefOid) \(.baseRefName)"')" || return 0
  while read -r number other_head other_base; do
    [[ -n "$number" && "$number" != "$pr" ]] || continue
    [[ "$other_base" != "$branch" ]] || return 0
    status="$(gh api "repos/$repo/compare/$head...$other_head" --jq .status)" || return 0
    [[ "$status" != ahead && "$status" != identical ]] || return 0
  done <<<"$others"
  return 1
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
  stale_head=false local_proof=''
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
  # the owner's own merge may go without green CI: --no-ci where none ran, or --owner-skip-ci, run by him, over the
  # checks still running or failed; loom refuses an agent's. Local proof is loom's own verdict, never a flag here.
  local waived=()
  if $no_ci; then waived+=(--no-ci); fi
  if $owner_skip; then waived+=(--early); fi
  checked="$(loom --json gate check --pr "$url" --before merge --head "$head" --base "$base" ${waived[@]+"${waived[@]}"})" || code=$?
  case "$code" in
    0)
      gate_open=false
      local_proof="$(jq -c '.ready.local_proof // empty' <<<"$checked")";;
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
# A check as the script names it: its name and its own link (GitHub lets two checks share a name, never a link).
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

check_behind() {
  behind="$(gh api "repos/$repo/compare/$base...$head" --jq .behind_by)"
  [[ "$behind" =~ ^[0-9]+$ ]] || { echo "Could not compare $head with $base; not merging." >&2; exit 1; }
}

gated=false gate_open=false stale_head=false shown_gate='' shown_notice='' local_proof=''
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
    $no_ci || [[ -n "$local_proof" ]] || { echo "Run the repo's local checks, then re-run with --no-ci." >&2; exit 3; }
  else
    notice="$(jq -r --argjson ig "$ignored_json" '.[] | select(.name as $n | $ig | index($n)) | select(.bucket == "fail" or .bucket == "cancel")
      | "Ignoring \(.bucket)ed check: \(.name)"' <<<"$checks" | sort -u)"
    [[ -z "$notice" || "$notice" == "$shown_notice" ]] || { echo "$notice"; shown_notice="$notice"; }
    blocking="$(jq -c --argjson ig "$ignored_json" 'map(select(.name as $n | $ig | index($n) | not))' <<<"$checks")"
    failed="$(jq -r "$check_id"' .[] | select(.bucket == "fail" or .bucket == "cancel") | id' <<<"$blocking" | sort -u)"
    if [[ -n "$failed" ]] && ! $owner_skip && [[ -z "$local_proof" ]]; then
      printf 'Failing checks, not merging:\n%s\n' "$failed" >&2; exit 1
    fi
    if ! $owner_skip && jq -e 'any(.[]; .bucket == "pending")' <<<"$blocking" >/dev/null; then sleep 30; continue; fi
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
  method="$(merge_method)" || exit 1
  gh pr merge "$pr" -R "$repo" "$method" --match-head-commit "$head" >/dev/null
  if [[ -n "$local_proof" ]]; then
    gh pr comment "$pr" -R "$repo" --body "$(jq -r .summary <<<"$local_proof")" >/dev/null \
      || echo "Could not say on $repo#$pr which checks ran where; loom recorded it on the PR's items." >&2
  fi
  finish; exit 0
done
if $gate_open; then
  echo "$repo#$pr is still not ready at the timeout; not merging. Re-run to keep waiting." >&2
  exit 5
fi
echo "Timed out waiting for $repo#$pr; re-run to keep waiting." >&2
exit 1
