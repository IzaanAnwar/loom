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
  "api repos/"*) echo 0;;
  "repo view") echo main;;
  *) exit 0;;
esac
EOF
cat >"$tmp/bin/loom" <<'EOF'
#!/usr/bin/env bash
case "$*" in
  "--json sync gh --pr "*) echo "{\"pr\":{\"own\":true,\"work_id\":\"W-1\",\"head_sha\":\"${SYNCED_HEAD}\",\"base\":\"${SYNCED_BASE}\"}}";;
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
run aaaa aaaa
grep -q -- '--match-head-commit aaaa' "$tmp/merged" || { echo "FAIL: the synced head was not merged" >&2; exit 1; }
echo "ok: merge-when-green merges only the head and base loom synced"
