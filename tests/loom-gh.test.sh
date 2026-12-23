#!/usr/bin/env bash
# Run: tests/loom-gh.test.sh (builds loom; a fake gh stands for GitHub, so nothing is read from or written to it)
# WI-4 proofs through the real binary: sync fills pr and is idempotent, other authors' PRs are read-only,
# merge-when-green.sh waits until a PR is ready and records the merge once, KPIs refuse a person grouping,
# release record reads a fixture clone.
set -euo pipefail
r="$(cd "$(dirname "$0")/.." && pwd)"
t="$(mktemp -d)"; trap 'rm -rf "$t"' EXIT
if [[ -z "${LOOM_BIN:-}" ]]; then
  cargo build -q --manifest-path "$r/loom/Cargo.toml"
  LOOM_BIN="${CARGO_TARGET_DIR:-$r/loom/target}/debug/loom"
fi
mkdir -p "$t/bin" "$t/clones"
ln -s "$LOOM_BIN" "$t/bin/loom"
# The owner merges from this script, which runs under Claude Code: no agent ancestry here.
sed -e "s#^clones = .*#clones = \"$t/clones\"#" -e 's#^ancestors = .*#ancestors = []#' "$r/loom/fixtures/test-loom.toml" >"$t/loom.toml"
source "$r/tests/scratch-store.sh"
export PATH="$t/bin:$PATH" LOOM_DB="$t/loom.db" LOOM_CONFIG="$t/loom.toml" LOOM_NOW="2026-11-03T12:00:00Z"
unset LOOM_SESSION LOOM_AGENT LOOM_RUN LOOM_ACTOR CLAUDE_CODE_SESSION_ID CLAUDECODE
loom doctor >/dev/null || true
never_asks_the_owner "$LOOM_DB"
export FAKE_LOG="$t/gh.log" FAKE_DIR="$t" MWG_TIMEOUT_SEC=4 MWG_POLL_SEC=1
ok() { echo "ok   $1"; }; bad() { echo "FAIL $1" >&2; exit 1; }
chk() { [[ "$2" == "$3" ]] && ok "$1" || bad "$1 (got '$2', want '$3')"; }
q() { sqlite3 "$LOOM_DB" "$1"; }

w_alerts="$(loom --json work new "Expiring-certificate alerts" --repo acme-app --type feature --area notifications | jq -r .work.id)"
w_digest="$(loom --json work new "Alert digest" --repo acme-app --type feature --area ui | jq -r .work.id)"
w_settings="$(loom --json work new "Alert settings page" --repo acme-app --type feature | jq -r .work.id)"
w_big="$(loom --json work new "Split the alert module" --repo acme-app --type chore | jq -r .work.id)"
lower() { tr '[:upper:]' '[:lower:]' <<<"$1"; }
sed -e "s/item-131/$(lower "$w_alerts")/g; s/ITEM-131/$w_alerts/g; s/item-132/$(lower "$w_digest")/g" \
    -e "s/item-130/$(lower "$w_settings")/g; s/ITEM-130/$w_settings/g" \
    -e "s/item-133/$(lower "$w_big")/g; s/ITEM-133/$w_big/g" -e "s/CyOtherLogin/cy-gh/g" \
    "$r/loom/fixtures/gh/graphql-repos.json" >"$t/search.json"

cat >"$t/bin/gh" <<'GH'
#!/usr/bin/env bash
echo "gh $*" >>"$FAKE_LOG"
search() {
  local s; s="$(cat "$FAKE_DIR/search.json")"
  if [[ -f "$FAKE_DIR/pushed-540" ]]; then
    h="$(cat "$FAKE_DIR/pushed-540")"; h="${h:-4e3a4ead540}"
    s="$(jq --arg h "$h" '(.data.open.nodes[] | select(.number == 540)) |= (.headRefOid = $h
          | .commits.nodes[0].commit.oid = $h | .updatedAt = "2026-11-03T12:00:45Z")' <<<"$s")"
  fi
  if [[ -f "$FAKE_DIR/green-560" ]]; then
    s="$(jq '(.data.open.nodes[] | select(.number == 560)) |= (.commits.nodes[0].commit.statusCheckRollup.state = "SUCCESS"
          | .commits.nodes[0].commit.statusCheckRollup.contexts.nodes = [])' <<<"$s")"
  fi
  if [[ -f "$FAKE_DIR/merged-560" ]]; then
    jq '(.data.open.nodes[] | select(.number == 560)) |= (.state = "MERGED" | .mergedAt = "2026-11-03T12:05:00Z"
          | .closedAt = "2026-11-03T12:05:00Z" | .mergeCommit = {"oid": "m3rg3d560"})
        | .data.done.nodes += [.data.open.nodes[] | select(.number == 560)]
        | .data.open.nodes |= map(select(.number != 560))' <<<"$s"
  else echo "$s"; fi
}
case "$*" in
  "api graphql -f query="*"pullRequest(number: "*)
    n="$(sed -E 's/.*pullRequest\(number: ([0-9]+)\).*/\1/' <<<"$*" | head -1)"
    search | jq --argjson n "$n" '[.data.open.nodes[], .data.done.nodes[]] | map(select(.number == $n))[0]
      | {data: {r0: {nameWithOwner: .repository.nameWithOwner, pullRequest: .}}}';;
  "api graphql -f query="*"is:issue"*) echo '{"data": {}}';;
  "api graphql -f query="*) search;;
  "pr view"*"state,isDraft"*)
    search | jq -r --argjson n "$3" '[.data.open.nodes[], .data.done.nodes[]] | map(select(.number == $n))[0]
      | "OPEN false CLEAN \(.baseRefName) \(.headRefOid)"';;
  "api repos/"*"/compare/"*) echo 0;;
  "pr checks"*) echo '[{"name":"build","bucket":"pass"}]';;
  "pr merge"*) touch "$FAKE_DIR/merged-560"; echo merged;;
  "pr view"*"baseRefName,mergeCommit"*) echo "release m3rg3d560 false 3f9a2c1d0e item-x";;
  "repo view"*) echo main;;
  "api repos/"*"/branches/"*) echo true;;
  *) echo "unexpected gh $*" >&2; exit 1;;
esac
GH
chmod +x "$t/bin/gh"

app=https://github.com/acme/acme-app/pull
team=https://github.com/acme/acme-domains/pull/120

s="$(loom --json sync gh)"
chk "sync sees every PR" "$(jq .prs_seen <<<"$s")" 7
chk "one gh graphql call for every repo's PRs" "$(grep -c 'is:pr is:open' "$FAKE_LOG")" 1
chk "and one for issues and deploys" "$(grep -c 'p0a: search' "$FAKE_LOG")" 1
chk "the sync's health is recorded" "$(q "select json_extract(value, '\$.ok_at') is not null from meta where key='sync.gh'")" 1
chk "pr rows" "$(q 'select count(*) from pr')" 7
chk "an own PR idle past review.stale_days is stale" "$(q 'select awaiting from pr where number = 540')" stale
chk "awaiting: own open PR on the owner, team PR on the team" "$(q "select awaiting from pr where number in (560, 120) order by number")" "$(printf 'team\nowner')"
chk "the draft waits on nobody" "$(q 'select awaiting from pr where number = 561')" none
chk "each PR keeps the branch it merges into" "$(q "select base from pr where number in (560, 120) order by number")" "$(printf 'patch-release\nrelease')"
chk "the PR moves its work to in_review" "$(loom --json work show "$w_alerts" | jq -r .work.state)" in_review
chk "billing paths and a cut-short file list ask the owner nothing" "$(q "select count(*) from decision")" 0
code=0; loom gate check --pr "$app/562" --before merge >/dev/null 2>&1 || code=$?
chk "a PR with no review is not ready: its merge check exits 5" "$code" 5
chk "review.owner doesn't count the owner's own PRs (ITEM-242)" "$(loom --json capacity | jq -r '.limits[] | select(.name == "review.owner") | .load')" 0
chk "the stale PR is its own number, not owner load" "$(loom --json capacity | jq -r '.limits[] | select(.name == "review.stale") | .load')" 1
loom capacity | grep -q 'stale 1' && ok "the capacity line shows stale 1" || bad "capacity line: $(loom capacity)"
chk "review.team counts the team PR" "$(loom --json capacity | jq -r '.limits[] | select(.name == "review.team") | .load')" 1
events="$(q 'select count(*) from event')"
chk "lifecycle events" "$(q "select count(*) from event where type like 'pr.%'")" "$(jq .events <<<"$s")"

chk "pr list --mine: own open and draft PRs, newest first" "$(loom --json pr list --mine | jq -c 'map(.number)')" "[562,561,560,540]"
chk "pr list marks other authors' PRs read-only" "$(loom --json pr list --repo acme-domains | jq -c 'map([.number, .own])')" "[[120,false]]"
chk "pr list --state merged" "$(loom --json pr list --state merged | jq -c 'map(.number)')" "[555]"
s2="$(loom --json sync gh)"
chk "a rerun adds no events" "$(q 'select count(*) from event')" "$events"
chk "a rerun reports none" "$(jq .events <<<"$s2")" 0
LOOM_NOW="2026-11-03T12:00:30Z" loom --json sync gh --if-stale 60s | jq -e .skipped >/dev/null && ok "--if-stale skips a fresh sync" || bad "--if-stale"
chk "the skipped sync made no call" "$(grep -c 'is:pr is:open' "$FAKE_LOG")" 2

chk "another author's PR is read-only" "$(loom --json sync gh --pr "$team" | jq -r '[.pr.own, .pr.author_id] | join(" ")')" "false cy"
for spec in acme/acme-domains#120 domains#120 acme-domains#120; do
  chk "--pr $spec syncs that PR" "$(loom --json sync gh --pr "$spec" | jq -r .pr.url)" "$team"
done
code=0; loom sync gh --pr nope#1 >/dev/null 2>&1 || code=$?
chk "--pr with an unknown repo key is a usage error" "$code" 2
code=0; "$r/scripts/merge-when-green.sh" acme/acme-domains 120 >/dev/null 2>"$t/err" || code=$?
chk "merge-when-green refuses another author's PR" "$code" 4

code=0; "$r/scripts/merge-when-green.sh" acme/acme-app 540 >/dev/null 2>"$t/err" || code=$?
chk "merge-when-green refuses a PR without a work item" "$code" 5
grep -q 'no loom work item' "$t/err" && ok "and says to link one" || bad "no-work message: $(cat "$t/err")"

code=0; loom gate check --pr "$app/560" --before merge >/dev/null 2>&1 || code=$?
chk "gate check exits 5 while the PR is red and unreviewed" "$code" 5
code=0; "$r/scripts/merge-when-green.sh" acme/acme-app 560 >/dev/null 2>"$t/err" || code=$?
chk "merge-when-green exits 5 while it is not ready" "$code" 5
chk "and does not merge" "$(grep -c 'gh pr merge' "$FAKE_LOG" || true)" 0

touch "$FAKE_DIR/green-560"
loom sync gh --pr "$app/560" >/dev/null
loom evidence add --work "$w_alerts" --kind review --pass --ref "$app/560" --revision 3f9a2c1d0e --note "two reviewers" >/dev/null
chk "ready: one line for the owner, no approval" "$(q "select count(*) from decision where state = 'open' and what like 'Ready to merge: app#560%'")" 1
# Relayed words alone hand nothing over: this database asks no owner proof, so an agent's handover is refused.
code=0; CLAUDE_CODE_SESSION_ID=agent-1 loom pr merge "$app/560" --relayed --context "merge it" >/dev/null 2>"$t/err" || code=$?
chk "a relayed handover without the owner's confirmation is refused" "$code" 3
chk "and merges nothing" "$(grep -c 'gh pr merge' "$FAKE_LOG" || true)" 0
# The owner merges a ready PR himself (run from his own terminal).
code=0; "$r/scripts/merge-when-green.sh" acme/acme-app 560 >"$t/out" 2>"$t/err" || code=$?
chk "merge-when-green merges once it is ready" "$code" 0
chk "the Ready line goes with the merge" "$(q "select state from decision where what like 'Ready to merge: app#560%'")" done
chk "pr.merged once" "$(q "select count(*) from event where type = 'pr.merged' and subject = '$app/560'")" 1
LOOM_NOW="2026-11-03T12:10:00Z" loom sync gh >/dev/null
chk "the minute sync adds no second pr.merged" "$(q "select count(*) from event where type = 'pr.merged' and subject = '$app/560'")" 1
chk "the row is merged" "$(q "select state || ' ' || merge_sha from pr where number = 560")" "merged m3rg3d560"
mv "$FAKE_DIR/merged-560" "$FAKE_DIR/held"; events="$(q 'select count(*) from event')"
LOOM_NOW="2026-11-03T12:05:00Z" loom sync gh >/dev/null
chk "a sync fetched before the newest one does not regress the row" "$(q "select state from pr where number = 560")" merged
chk "and adds no events" "$(q 'select count(*) from event')" "$events"
mv "$FAKE_DIR/held" "$FAKE_DIR/merged-560"
# LOOM-216: with loom serve stuck, `loom sync gh` alone refreshes every open PR's head through the same sync.
touch "$FAKE_DIR/pushed-540"
LOOM_NOW="2026-11-03T12:11:00Z" loom sync gh >/dev/null
chk "sync gh with no arguments refreshes open PR heads" "$(q 'select head_sha from pr where number = 540')" 4e3a4ead540

# LOOM-308 (Yoru 3, Sora 5): work link and evidence add sync the one PR whose head loom doesn't know yet.
q "delete from pr where number = 561"
LOOM_NOW="2026-11-03T12:12:00Z" loom work link "$w_settings" acme-app#561 >/dev/null && ok "work link syncs a PR loom hasn't seen" || bad "work link of an unsynced PR"
chk "and links it" "$(q "select count(*) from pr_link where work_id = '$w_settings' and pr_url = '$app/561'")" 1
loom work link "$w_big" acme-app#540 >/dev/null
echo 5f00d5400b5f00d5400b >"$FAKE_DIR/pushed-540"
calls="$(grep -c 'pullRequest(number: 540)' "$FAKE_LOG" || true)"
e="$(LOOM_NOW="2026-11-03T12:30:00Z" loom --json evidence add --work "$w_big" --kind review --revision 5f00d54 --ref acme-app#540 --note "read the diff")"
chk "evidence add on a fresh head syncs that PR first" "$(grep -c 'pullRequest(number: 540)' "$FAKE_LOG")" "$((calls + 1))"
chk "and stores the full head for a short SHA" "$(jq -r .revision <<<"$e")" 5f00d5400b5f00d5400b
chk "--note is the body" "$(jq -r .body_md <<<"$e")" "read the diff"

code=0; loom --json kpi --by actor >"$t/kpi" 2>/dev/null || code=$?
chk "kpi --by actor is a usage error" "$code" 2
code=0; loom --json kpi --by author >/dev/null 2>"$t/err" || code=$?
grep -q 'never grouped by person' "$t/err" && ok "and says why" || bad "kpi person message"
chk "kpi --by repo groups" "$(loom --json kpi --by repo | jq -r '.kpis[] | select(.id == "lead_time_merged") | .groups[0].key')" acme-app
chk "kpi hides lead time to prod" "$(loom --json kpi | jq -r '.kpis[] | select(.id == "lead_time_prod") | .shown')" false

c="$t/clones/acme-app"; mkdir -p "$c"
g() { git -C "$c" -c user.email=t@example.com -c user.name=t "$@"; }
g init -q -b main; echo a >"$c/a"; g add a; g commit -q -m first; g tag rel-v0.3.18
g checkout -q -b "$(lower "$w_alerts")-expiry-alerts"; echo b >"$c/b"; g add b; g commit -q -m alerts
g checkout -q main; g merge -q --no-ff "$(lower "$w_alerts")-expiry-alerts" -m "Merge pull request #560 from acme/x"
echo c >"$c/c"; g add c; g commit -q -m "feat: digest" -m "Closes $w_digest"; g tag rel-v0.3.19
rel="$(LOOM_NOW="2026-11-03T13:00:00Z" loom --json release record --tag app=rel-v0.3.19)"
chk "release record lists the shipped work" "$(jq -c .release.work_ids <<<"$rel")" "[\"$w_alerts\",\"$w_digest\"]"
chk "from the previous tag" "$(jq -r '.shipped[0].prev' <<<"$rel")" rel-v0.3.18
chk "the work is marked released" "$(loom --json work show "$w_alerts" | jq -r .work.released_in)" REL-1
chk "recording it again changes nothing" "$(loom --json release record --tag app=rel-v0.3.19 | jq -r '[.existing, .release.id] | join(" ")')" "true REL-1"
echo "smoke: shipped" >"$t/checks.md"
chk "release verify" "$(loom --json release verify REL-1 -f "$t/checks.md" | jq -r '.verified_at != null')" true
chk "rebuild finds the projections right" "$(loom --json rebuild | jq .changed)" 0
echo "all passed"
