#!/usr/bin/env bash
# merge-when-green.sh merges only the head and base loom synced for its gate check: run with fake gh and loom on
# PATH, a head or base that moved between the two reads is never merged, and a matching one is merged with
# --match-head-commit.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/bin"
cat >"$tmp/bin/gh" <<'EOF'
#!/usr/bin/env bash
case "$1 $2" in
  "pr view") echo "OPEN false CLEAN ${GH_BASE} ${GH_HEAD}";;
  "pr merge") echo "$*" >>"$MARK";;
  "pr checks") echo '[{"name":"ci","bucket":"pass"}]';;
  "api repos/"*) echo "${BEHIND:-0}";;
  "pr update-branch") echo "$*" >>"$UPDATED";;
  "repo view") echo main;;
  *) exit 0;;
esac
EOF
cat >"$tmp/bin/loom" <<'EOF'
#!/usr/bin/env bash
case "$*" in
  "--json sync gh --pr "*) echo "{\"pr\":{\"own\":true,\"work_id\":\"W-1\",\"head_sha\":\"${SYNCED_HEAD}\",\"base\":\"${SYNCED_BASE}\"}}";;
  *"gate check"*) if [[ -n "${STUCK:-}" ]]; then echo "{\"ok\":false,\"ready\":{\"missing\":[\"${STUCK}\"],\"stuck\":[\"${STUCK}\"]}}"; exit 5; fi
    if [[ -n "${RUNNING:-}" ]]; then echo "{\"ok\":false,\"ready\":{\"missing\":[\"${RUNNING}\"]}}"; exit 5; fi
    if [[ -n "${REFUSED:-}" ]]; then echo "{\"ok\":false,\"refused\":\"${REFUSED}\",\"ready\":{\"missing\":[\"${MISSING}\"]}}"; exit 5; fi
    if [[ -n "${CLAIMS:-}" ]]; then echo "{\"ok\":false,\"claims\":{\"text\":\"${CLAIMS}\"}}"; exit 5; fi
    if [[ -n "${BUSY_ONCE:-}" && ! -e "$BUSY_ONCE" ]]; then
      touch "$BUSY_ONCE"
      echo '{"ok":false,"claims":{"reason":"busy","text":"loom: busy: judging it ran out of time"}}'; exit 5
    fi
    echo '{}';;
  *) echo '{}';;
esac
EOF
chmod +x "$tmp/bin/gh" "$tmp/bin/loom"

run() {
  PATH="$tmp/bin:$PATH" MARK="$tmp/merged" GH_HEAD="$1" SYNCED_HEAD="$2" GH_BASE="${3:-release}" \
    SYNCED_BASE="${4:-release}" MWG_TIMEOUT_SEC=3 MWG_POLL_SEC=1 \
    bash "$here/merge-when-green.sh" acme/app 5 --keep-branch >/dev/null 2>&1 || true
}

run aaaa bbbb
[[ ! -e "$tmp/merged" ]] || { echo "FAIL: merged a head loom did not sync" >&2; exit 1; }
run aaaa aaaa release stale
[[ ! -e "$tmp/merged" ]] || { echo "FAIL: merged a PR whose base moved since loom synced it" >&2; exit 1; }
code=0
err="$(PATH="$tmp/bin:$PATH" MARK="$tmp/merged" GH_HEAD=aaaa SYNCED_HEAD=aaaa GH_BASE=release SYNCED_BASE=release \
  CLAIMS="conflicts with s2 on src/app.rs" MWG_TIMEOUT_SEC=30 MWG_POLL_SEC=10 \
  bash "$here/merge-when-green.sh" acme/app 5 --keep-branch 2>&1 >/dev/null)" || code=$?
[[ $code == 5 && ! -e "$tmp/merged" ]] || { echo "FAIL: a claims conflict did not stop at once with exit 5 ($code)" >&2; exit 1; }
[[ "$err" == *"conflicts with s2 on src/app.rs"* ]] || { echo "FAIL: the claims text was not shown: $err" >&2; exit 1; }
PATH="$tmp/bin:$PATH" MARK="$tmp/merged" GH_HEAD=aaaa SYNCED_HEAD=aaaa GH_BASE=release SYNCED_BASE=release \
  BUSY_ONCE="$tmp/busy" MWG_TIMEOUT_SEC=30 MWG_POLL_SEC=1 \
  bash "$here/merge-when-green.sh" acme/app 5 --keep-branch >/dev/null 2>&1 || true
[[ -e "$tmp/busy" ]] || { echo "FAIL: the busy claims check was never asked" >&2; exit 1; }
grep -q -- '--match-head-commit aaaa' "$tmp/merged" || { echo "FAIL: a busy claims check stopped the merge instead of being asked again" >&2; exit 1; }
rm -f "$tmp/merged"
code=0
err="$(PATH="$tmp/bin:$PATH" MARK="$tmp/merged" GH_HEAD=aaaa SYNCED_HEAD=aaaa GH_BASE=release SYNCED_BASE=release \
  STUCK="the PR's agent clears it: fails without the fix: no evidence" MWG_TIMEOUT_SEC=30 MWG_POLL_SEC=10 \
  bash "$here/merge-when-green.sh" acme/app 5 --keep-branch 2>&1 >/dev/null)" || code=$?
[[ $code == 5 && ! -e "$tmp/merged" ]] || { echo "FAIL: missing evidence did not stop at once with exit 5 ($code)" >&2; exit 1; }
[[ "$err" == *"waiting will not clear it"*"the PR's agent clears it: fails without the fix"* ]] || { echo "FAIL: what is missing was not said: $err" >&2; exit 1; }
code=0
err="$(PATH="$tmp/bin:$PATH" MARK="$tmp/merged" GH_HEAD=aaaa SYNCED_HEAD=aaaa GH_BASE=release SYNCED_BASE=release \
  REFUSED="the owner merges acme/app#5" MISSING="no review recorded for aaaa" MWG_TIMEOUT_SEC=30 MWG_POLL_SEC=10 \
  bash "$here/merge-when-green.sh" acme/app 5 --keep-branch 2>&1 >/dev/null)" || code=$?
[[ $code == 5 && ! -e "$tmp/merged" ]] || { echo "FAIL: a refused merge did not stop at once with exit 5 ($code)" >&2; exit 1; }
[[ "$err" == *"not yours to merge: the owner merges"*"no review recorded for aaaa"* ]] || { echo "FAIL: a refusal hid what else is missing: $err" >&2; exit 1; }
code=0
started=$SECONDS
PATH="$tmp/bin:$PATH" MARK="$tmp/merged" GH_HEAD=aaaa SYNCED_HEAD=aaaa GH_BASE=release SYNCED_BASE=release \
  RUNNING="checks still running on aaaa" MWG_TIMEOUT_SEC=2 MWG_POLL_SEC=1 \
  bash "$here/merge-when-green.sh" acme/app 5 --keep-branch >/dev/null 2>&1 || code=$?
[[ $code == 5 && $((SECONDS - started)) -ge 2 ]] || { echo "FAIL: running checks were not waited for ($code)" >&2; exit 1; }
run aaaa aaaa
grep -q -- '--match-head-commit aaaa' "$tmp/merged" || { echo "FAIL: the synced head was not merged" >&2; exit 1; }
rm -f "$tmp/merged"
code=0
err="$(PATH="$tmp/bin:$PATH" MARK="$tmp/merged" UPDATED="$tmp/updated" GH_HEAD=cccc SYNCED_HEAD=cccc GH_BASE=release \
  SYNCED_BASE=release MWG_EXPECT_HEAD=aaaa MWG_TIMEOUT_SEC=30 MWG_POLL_SEC=1 \
  bash "$here/merge-when-green.sh" acme/app 5 --keep-branch 2>&1 >/dev/null)" || code=$?
[[ $code == 6 && ! -e "$tmp/merged" ]] || { echo "FAIL: merged a head other than the confirmed one ($code)" >&2; exit 1; }
[[ "$err" == *"moved to cccc since aaaa was confirmed"* ]] || { echo "FAIL: the moved head was not said: $err" >&2; exit 1; }
code=0
PATH="$tmp/bin:$PATH" MARK="$tmp/merged" UPDATED="$tmp/updated" GH_HEAD=aaaa SYNCED_HEAD=aaaa GH_BASE=release \
  SYNCED_BASE=release MWG_EXPECT_HEAD=aaaa BEHIND=2 MWG_TIMEOUT_SEC=30 MWG_POLL_SEC=1 \
  bash "$here/merge-when-green.sh" acme/app 5 --keep-branch >/dev/null 2>&1 || code=$?
[[ $code == 6 && ! -e "$tmp/merged" && -e "$tmp/updated" ]] || { echo "FAIL: a behind PR with a pinned head was merged or not updated ($code)" >&2; exit 1; }
PATH="$tmp/bin:$PATH" MARK="$tmp/merged" UPDATED="$tmp/updated" GH_HEAD=aaaa SYNCED_HEAD=aaaa GH_BASE=release \
  SYNCED_BASE=release MWG_EXPECT_HEAD=aaaa MWG_TIMEOUT_SEC=3 MWG_POLL_SEC=1 \
  bash "$here/merge-when-green.sh" acme/app 5 --keep-branch >/dev/null 2>&1 || true
grep -q -- '--match-head-commit aaaa' "$tmp/merged" || { echo "FAIL: the confirmed head was not merged" >&2; exit 1; }
echo "ok: merge-when-green merges only the head and base loom synced, stops at once on a claims conflict, a refusal (naming what else is missing) or what no wait clears, waits for running checks, merges only a pinned head, and asks a busy claims check again"
