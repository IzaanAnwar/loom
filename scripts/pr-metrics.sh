#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
pr-metrics.sh OWNER/REPO [--since YYYY-MM-DD]   (read-only; default: the last 30 days)

One row per PR merged since the date:
  rounds    "Review round" headings in the PR body (or the highest round number, if larger)
  ci_fail   failed pull_request workflow runs on the PR's head branch between opening the PR and merging it
  qa_found  issues labelled found-in-qa, created since the date, that mention the PR or an issue it closes
  issue>merge  days from the earliest closing issue's creation to the merge
Totals at the bottom. qa_found and issue>merge read GitHub issues, so they cover work tracked there before the move
to Linear; Linear-tracked PRs show 0 and -.
EOF
}

repo='' since=''
while (( $# )); do
  case "$1" in
    -h|--help|help) usage; exit 0;;
    --since) [[ $# -ge 2 ]] || { usage >&2; exit 2; }; since="$2"; shift;;
    *) [[ -z "$repo" ]] || { usage >&2; exit 2; }; repo="$1";;
  esac
  shift
done
[[ "$repo" =~ ^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$ ]] || { echo "Not OWNER/REPO: $repo" >&2; usage >&2; exit 2; }
[[ -z "$since" || "$since" =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] || { echo "--since must be YYYY-MM-DD" >&2; exit 2; }

python3 -I - "$repo" "$since" <<'PY'
import datetime as dt, json, re, subprocess, sys

repo, since = sys.argv[1], sys.argv[2]
since = since or (dt.date.today() - dt.timedelta(days=30)).isoformat()

def gh(*args):
    return subprocess.run(["gh", *args], check=True, capture_output=True, text=True).stdout

def gh_json(*args):
    return json.loads(gh(*args) or "[]")

def ts(s):
    return dt.datetime.fromisoformat(s.replace("Z", "+00:00"))

query = """query($q: String!, $endCursor: String) {
  search(query: $q, type: ISSUE, first: 50, after: $endCursor) {
    pageInfo { hasNextPage endCursor }
    nodes { ... on PullRequest { number title body createdAt mergedAt headRefName
      closingIssuesReferences(first: 10) { nodes { number createdAt } } } }
  }
}"""
out = gh("api", "graphql", "--paginate", "-f", f"query={query}",
         "-f", f"q=repo:{repo} is:pr is:merged merged:>={since}", "--jq", ".data.search.nodes[] | tojson")
prs = sorted((json.loads(line) for line in out.splitlines() if line.strip()), key=lambda p: p["mergedAt"])

labels = gh_json("label", "list", "-R", repo, "--search", "found-in-qa", "--json", "name")
has_label = any(l["name"] == "found-in-qa" for l in labels)
qa_issues = []
if has_label:
    qa_issues = gh_json("issue", "list", "-R", repo, "--label", "found-in-qa", "--state", "all", "--limit", "500",
                              "--search", f"created:>={since}", "--json", "number,title,body")

heading = re.compile(r"^\W*Review round\b(?:\s+(\d+))?", re.I | re.M)

def rounds(body):
    found = heading.findall(body or "")
    return max([len(found)] + [int(n) for n in found if n])

def ci_failures(pr):
    runs = gh_json("run", "list", "-R", repo, "--branch", pr["headRefName"], "--event", "pull_request", "--status", "failure",
                         "--limit", "200", "--json", "createdAt")
    return sum(1 for r in runs if ts(pr["createdAt"]) <= ts(r["createdAt"]) < ts(pr["mergedAt"]))

def qa_found(pr):
    nums = {pr["number"]} | {i["number"] for i in pr["closingIssuesReferences"]["nodes"]}
    ref = re.compile(r"(?:#|/(?:pull|issues)/)(%s)\b" % "|".join(map(str, nums)))
    return sum(1 for i in qa_issues if ref.search(f"{i['title']}\n{i['body']}"))

def lead_days(pr):
    created = [ts(i["createdAt"]) for i in pr["closingIssuesReferences"]["nodes"]]
    return (ts(pr["mergedAt"]) - min(created)).total_seconds() / 86400 if created else None

rows = []
for pr in prs:
    rows.append((pr["number"], rounds(pr["body"]), ci_failures(pr), qa_found(pr), lead_days(pr), pr["title"]))

print(f"{repo}: {len(rows)} PRs merged since {since}\n")
print(f"{'PR':>6} {'rounds':>6} {'ci_fail':>7} {'qa_found':>8} {'issue>merge':>11}  title")
for n, r, c, q, d, title in rows:
    days = f"{d:.1f}d" if d is not None else "-"
    print(f"{'#' + str(n):>6} {r:>6} {c:>7} {q:>8} {days:>11}  {title[:60]}")
leads = [d for *_, d, _ in rows if d is not None]
avg = f"{sum(leads) / len(leads):.1f}d avg ({len(leads)} with an issue)" if leads else "-"
print(f"{'total':>6} {sum(r[1] for r in rows):>6} {sum(r[2] for r in rows):>7} {sum(r[3] for r in rows):>8}  {avg}")
if not has_label:
    print("\nqa_found is 0: the repo has no found-in-qa label. Add it with: gh label create found-in-qa -R " + repo)
PY
