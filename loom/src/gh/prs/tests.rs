use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::*;
use crate::gh::cmd::Output;

const T0: &str = "2026-11-03T10:00:00.000Z";

fn at(mins: i64) -> Ts {
    let t0: Ts = T0.parse().unwrap();
    if mins >= 0 {
        t0.plus(std::time::Duration::from_secs(mins as u64 * 60))
    } else {
        t0.minus(std::time::Duration::from_secs((-mins) as u64 * 60))
    }
}

#[derive(Clone)]
struct FakePr {
    number: i64,
    state: &'static str,
    updated: Ts,
    head: String,
    base: &'static str,
}

/// A GitHub that answers the list and detail queries from its repos, by parsing them, and records each call.
#[derive(Default)]
struct Fake {
    repos: BTreeMap<String, Vec<FakePr>>,
    tips: BTreeMap<(String, String), String>,
    calls: Vec<String>,
    /// A detail call naming one of these with other PRs is refused as too big.
    heavy: Vec<i64>,
    /// Refused per alias (data with the alias null) instead of the whole call.
    per_alias: bool,
    /// Refused even alone.
    never: Vec<i64>,
    /// Repos whose alias answers NOT_FOUND.
    missing: Vec<String>,
    /// The call (1-based) that fails as the network or sign-in would, and what it says.
    fail_call: Option<(usize, &'static str)>,
    /// Detail calls naming more PRs than this time out, as `gh` shows it.
    slow_over: Option<usize>,
    /// The timeout comes as GitHub's HTML error page rather than its GraphQL message.
    slow_html: bool,
    remaining: u32,
}

fn url(repo: &str, n: i64) -> String {
    format!("https://github.com/{repo}/pull/{n}")
}

fn quoted<'a>(s: &'a str, key: &str) -> &'a str {
    let at = s.find(key).unwrap() + key.len();
    let rest = &s[at..];
    &rest[..rest.find('"').unwrap()]
}

fn light(repo: &str, p: &FakePr) -> Value {
    json!({"number": p.number, "url": url(repo, p.number), "state": p.state, "isDraft": false,
           "updatedAt": p.updated, "headRefOid": p.head, "baseRefName": p.base, "baseRefOid": "b",
           "mergedAt": null, "closedAt": null})
}

impl Fake {
    fn repo(mut self, repo: &str, prs: Vec<FakePr>) -> Fake {
        self.repos.insert(repo.into(), prs);
        self
    }

    /// What `gh api graphql` returns for `q`: GitHub's body on stdout, exiting non-zero when it carries errors.
    fn answer(&mut self, q: &str) -> std::result::Result<Vec<u8>, String> {
        crate::gh::cmd::graphql_answer(self.gh(q))
    }

    fn gh(&mut self, q: &str) -> Output {
        self.calls.push(q.to_string());
        if let Some((n, why)) = self.fail_call
            && n == self.calls.len()
        {
            return Output { stdout: Vec::new(), stderr: why.into(), success: false };
        }
        let mut data = serde_json::Map::new();
        let mut errors = Vec::new();
        let lines: Vec<&str> =
            q.lines().filter(|l| l.trim_start().starts_with('r') || l.trim_start().starts_with('p')).collect();
        let details: Vec<(String, String, i64)> = lines
            .iter()
            .filter(|l| l.contains("pullRequest(number:"))
            .map(|l| {
                let alias = l.trim_start().split(':').next().unwrap().to_string();
                let repo = format!("{}/{}", quoted(l, "owner: \""), quoted(l, "name: \""));
                let n = l.split("pullRequest(number: ").nth(1).unwrap().split(')').next().unwrap().parse().unwrap();
                (alias, repo, n)
            })
            .collect();
        if self.slow_over.is_some_and(|max| details.len() > max) {
            if self.slow_html {
                let page = "<html><head><title>502 Bad Gateway</title></head></html>";
                return Output { stdout: page.into(), stderr: "gh: HTTP 502".into(), success: false };
            }
            let msg = "Something went wrong while executing your query. This may be the result of a timeout, or it \
                       could be a GitHub bug.";
            let body = json!({"data": null, "errors": [{"message": msg}]}).to_string();
            return Output { stdout: body.into_bytes(), stderr: format!("gh: {msg}"), success: false };
        }
        let refused = |n: &i64| self.never.contains(n) || (details.len() > 1 && self.heavy.contains(n));
        if !self.per_alias && details.iter().any(|(_, _, n)| refused(n)) {
            let e = json!({"type": "RESOURCE_LIMITS_EXCEEDED", "message": "Resource limits for this query exceeded."});
            let body = json!({"data": null, "errors": [e]}).to_string().into_bytes();
            return Output {
                stdout: body,
                stderr: "gh: Resource limits for this query exceeded.".into(),
                success: false,
            };
        }
        for (alias, repo, n) in &details {
            if refused(n) {
                data.insert(alias.clone(), Value::Null);
                errors.push(json!({"type": "RESOURCE_LIMITS_EXCEEDED", "path": [alias],
                                   "message": "Resource limits for this query exceeded."}));
                continue;
            }
            let p = self.repos[repo].iter().find(|p| p.number == *n).unwrap();
            let node = json!({"number": n, "title": format!("PR {n}"), "url": url(repo, *n), "state": p.state,
                              "isDraft": false, "createdAt": T0, "updatedAt": p.updated, "headRefName": "b",
                              "headRefOid": p.head, "baseRefName": p.base});
            data.insert(alias.clone(), json!({"nameWithOwner": repo, "databaseId": 1, "pullRequest": node}));
        }
        for l in lines.iter().filter(|l| l.contains(": repository(") && !l.contains("pullRequest(number:")) {
            let alias = l.trim_start().split(':').next().unwrap().to_string();
            let repo = format!("{}/{}", quoted(l, "owner: \""), quoted(l, "name: \""));
            if self.missing.contains(&repo) {
                data.insert(alias.clone(), Value::Null);
                errors.push(json!({"type": "NOT_FOUND", "path": [alias], "message": format!("Could not resolve to a Repository with the name '{repo}'.")}));
                continue;
            }
            let prs = &self.repos[&repo];
            let mut out = json!({"nameWithOwner": repo, "databaseId": 1});
            for (key, open) in [("open: pullRequests(", true), ("done: pullRequests(", false)] {
                let Some(seg) = l.split(key).nth(1) else { continue };
                let args = &seg[..seg.find(") {").unwrap()];
                let from: usize =
                    args.split("after: \"c").nth(1).map_or(0, |c| c.split('"').next().unwrap().parse().unwrap());
                let size = if open { client::OPEN_PAGE } else { client::DONE_PAGE } as usize;
                let mut list: Vec<&FakePr> = prs.iter().filter(|p| (p.state == "OPEN") == open).collect();
                if !open {
                    list.sort_by_key(|p| std::cmp::Reverse(p.updated));
                }
                let page: Vec<Value> = list.iter().skip(from).take(size).map(|p| light(&repo, p)).collect();
                let more = from + size < list.len();
                out[if open { "open" } else { "done" }] = json!({"pageInfo": {"hasNextPage": more,
                    "endCursor": format!("c{}", from + size)}, "nodes": page});
            }
            for (k, seg) in l.split(": ref(qualifiedName: \"refs/heads/").skip(1).enumerate() {
                let branch = seg.split('"').next().unwrap().to_string();
                let tip = self.tips.get(&(repo.clone(), branch)).cloned().unwrap_or_else(|| "tip0".into());
                out[format!("b{k}")] = json!({"target": {"oid": tip}});
            }
            data.insert(alias, out);
        }
        self.remaining = self.remaining.saturating_sub(1);
        data.insert("rateLimit".into(), json!({"cost": 1, "remaining": self.remaining, "resetAt": T0}));
        let success = errors.is_empty();
        Output {
            stdout: json!({"data": data, "errors": errors}).to_string().into_bytes(),
            stderr: String::new(),
            success,
        }
    }

    fn read(&mut self, ask: &Ask) -> Got {
        read(ask, &mut |q| self.answer(q))
    }

    fn detail_calls(&self) -> Vec<Vec<i64>> {
        let nums = |q: &String| {
            q.split("pullRequest(number: ")
                .skip(1)
                .map(|s| s.split(')').next().unwrap().parse().unwrap())
                .collect::<Vec<i64>>()
        };
        self.calls.iter().filter(|q| q.contains("pullRequest(number:")).map(nums).collect()
    }
}

fn open_pr(number: i64) -> FakePr {
    FakePr { number, state: "OPEN", updated: at(-60), head: format!("h{number}"), base: "main" }
}

fn fake() -> Fake {
    Fake { remaining: 4_000, ..Default::default() }
}

/// The ask for `repos`, with every PR of `fake` stored as it is now unless `stale` names it.
fn ask_for(fake: &Fake, stored: &[(&str, i64)]) -> Ask {
    let mut ask = Ask::default();
    for (repo, prs) in &fake.repos {
        let bases = prs.iter().map(|p| (p.base.to_string(), Some("tip0".to_string()))).collect();
        ask.repos.push(RepoAsk { repo: repo.clone(), done_since: at(-24 * 60), bases });
        for p in prs.iter().filter(|p| stored.iter().any(|(r, n)| r == repo && *n == p.number)) {
            let state = if p.state == "OPEN" { PrState::Open } else { PrState::Merged };
            let known = Known {
                state,
                head: Some(p.head.clone()),
                updated_at: Some(p.updated),
                base: Some(p.base.into()),
                settling: false,
                read_at: Some(at(-120)),
            };
            ask.known.insert(url(repo, p.number), known);
        }
    }
    ask
}

fn all_stored(fake: &Fake) -> Vec<(&str, i64)> {
    fake.repos.iter().flat_map(|(r, prs)| prs.iter().map(move |p| (r.as_str(), p.number))).collect()
}

/// A sync where nothing changed over 14 repos is one light call: no PR is read in full.
#[test]
fn a_sync_with_nothing_changed_lists_fourteen_repos_in_one_call() {
    let mut f = fake();
    for i in 0..14 {
        f = f.repo(&format!("acme/repo{i}"), (1..=3).map(open_pr).collect());
    }
    let ask = ask_for(&f, &all_stored(&f));
    let got = f.read(&ask);
    assert_eq!(f.calls.len(), 1, "{:?}", f.calls);
    assert!(!f.calls[0].contains("statusCheckRollup"), "the list reads no details");
    assert!(f.detail_calls().is_empty());
    assert_eq!((got.stats.listed, got.stats.detailed, got.unchanged.len()), (42, 0, 42));
    assert!(got.repos.values().all(|r| r.missed.is_none()) && got.repos.len() == 14);
    assert_eq!(got.stats.cost, 1);
}

/// A PR whose update time or head moved, and one never stored, are read in full; the rest stand.
#[test]
fn a_changed_pr_is_read_in_full_and_the_rest_stand() {
    let mut f = fake().repo("acme/app", (1..=5).map(open_pr).collect());
    let ask = ask_for(&f, &[("acme/app", 1), ("acme/app", 2), ("acme/app", 3), ("acme/app", 4)]);
    let prs = f.repos.get_mut("acme/app").unwrap();
    prs[1].updated = at(0);
    prs[2].head = "moved".into();
    let got = f.read(&ask);
    assert_eq!(f.detail_calls(), vec![vec![5, 2, 3]], "the PR never read in full comes first");
    assert_eq!(got.stats.detailed, 3);
    let read: Vec<i64> = got.resp.data.as_ref().unwrap().prs().iter().map(|(_, p)| p.number).collect();
    assert_eq!(read, vec![5, 2, 3]);
    assert_eq!(got.unchanged, vec![url("acme/app", 1), url("acme/app", 4)]);
}

/// A repo with 250 open PRs is read page by page with GitHub's cursors, each PR once.
#[test]
fn every_open_pr_is_read_to_the_end_by_cursor() {
    let mut f = fake().repo("acme/app", (1..=250).map(open_pr).collect());
    let stored: Vec<(&str, i64)> = (1..=250).map(|n| ("acme/app", n)).collect();
    let ask = ask_for(&f, &stored);
    let got = f.read(&ask);
    assert_eq!(f.calls.len(), 3, "100, 100, 50");
    assert!(f.calls[1].contains("after: \"c100\"") && f.calls[2].contains("after: \"c200\""), "{}", f.calls[1]);
    assert!(!f.calls[1].contains("done: pullRequests("), "a list read to its end is not asked again");
    assert_eq!((got.stats.listed, got.unchanged.len()), (250, 250));
}

/// Done PRs are listed newest first back to the repo's `done_since`, no further.
#[test]
fn done_prs_are_listed_back_to_the_repos_last_full_read() {
    let done =
        |n: i64, mins: i64| FakePr { number: n, state: "MERGED", updated: at(mins), head: "h".into(), base: "main" };
    let mut prs: Vec<FakePr> = (1..=60).map(|n| done(n, -n)).collect();
    prs.push(done(99, -3 * 24 * 60));
    let mut f = fake().repo("acme/app", prs);
    let ask = ask_for(&f, &[]);
    let got = f.read(&ask);
    let list_calls = f.calls.iter().filter(|q| q.contains("done: pullRequests(")).count();
    assert_eq!(list_calls, 2, "50, then the page that reaches the older one");
    assert_eq!(got.stats.listed, 60, "the merge from three days ago is older than done_since");
    assert_eq!(got.stats.detailed, 60);
}

/// A detail call after the first that GitHub refuses as too big is read again in halves, down to the heavy PR
/// alone, and the sync says so though every call then succeeded.
#[test]
fn a_refused_detail_call_after_the_first_is_read_again_in_halves() {
    let mut f = fake().repo("acme/app", (1..=12).map(open_pr).collect());
    f.heavy = vec![11];
    let ask = ask_for(&f, &[]);
    let got = f.read(&ask);
    let batch = (DETAIL_NODES / client::detail_nodes()) as usize;
    assert!(batch < 11, "#11 is in a later call than the first: {batch}");
    assert_eq!(got.stats.detailed, 12, "{:?}", got.errors);
    assert!(got.errors.is_empty() && got.repos["acme/app"].missed.is_none());
    let calls = f.detail_calls();
    assert_eq!(calls[0], (1..=batch as i64).collect::<Vec<_>>(), "the first call stands");
    assert!(calls.iter().any(|c| c == &vec![11]), "the heavy PR is read alone: {calls:?}");
    assert!(got.stats.notes.iter().any(|n| n.contains("read again in halves")), "{:?}", got.stats.notes);
}

/// An answer with data whose refused aliases are null reads the others from it and each refused PR again alone.
#[test]
fn an_answer_with_data_and_refused_aliases_keeps_the_rest_and_reads_those_alone() {
    let mut f = fake().repo("acme/app", (1..=4).map(open_pr).collect());
    f.heavy = vec![2];
    f.per_alias = true;
    let ask = ask_for(&f, &[]);
    let got = f.read(&ask);
    assert_eq!(f.detail_calls(), vec![vec![1, 2, 3, 4], vec![2]]);
    assert_eq!(got.stats.detailed, 4, "{:?}", got.errors);
    assert!(got.stats.notes.iter().any(|n| n.contains("each is read again alone")), "{:?}", got.stats.notes);
}

/// A PR GitHub refuses even alone fails by itself, to be tried again by number: the others are read, and its repo
/// still counts as read in full.
#[test]
fn a_pr_refused_even_alone_fails_by_itself() {
    let mut f = fake().repo("acme/app", (1..=3).map(open_pr).collect()).repo("acme/other", vec![open_pr(1)]);
    f.never = vec![2];
    let ask = ask_for(&f, &[]);
    let got = f.read(&ask);
    assert_eq!(got.stats.detailed, 3, "acme/app #1 and #3, acme/other #1");
    assert_eq!(got.errors.len(), 1);
    assert!(got.errors[0].starts_with("acme/app#2: GitHub refuses to read it in full even alone"), "{:?}", got.errors);
    assert_eq!(got.unread.iter().map(|u| (u.repo.as_str(), u.number)).collect::<Vec<_>>(), vec![("acme/app", 2)]);
    assert!(got.repos["acme/app"].missed.is_none());
    assert!(got.repos["acme/other"].missed.is_none());
}

/// A repo GitHub can't read is reported; the others are read.
#[test]
fn a_repo_github_cannot_read_is_reported_and_the_others_are_read() {
    let mut f = fake().repo("acme/app", vec![open_pr(1)]).repo("acme/gone", vec![open_pr(1)]);
    f.missing = vec!["acme/gone".into()];
    let ask = ask_for(&f, &[]);
    let got = f.read(&ask);
    assert!(got.repos["acme/gone"].missed.as_deref().unwrap().contains("Could not resolve"));
    assert!(got.errors.iter().any(|e| e.starts_with("acme/gone: ")), "{:?}", got.errors);
    assert!(got.repos["acme/app"].missed.is_none());
    assert_eq!(got.stats.detailed, 1);
    assert!(got.stats.stopped.is_none());
}

/// A failed call stops the read: no call follows, the reason is the read's, and nothing is counted as read in full.
#[test]
fn a_failed_call_or_spent_rate_limit_stops_the_read() {
    let mut f = fake().repo("acme/app", (1..=3).map(open_pr).collect());
    f.fail_call = Some((2, "gh: Bad credentials (HTTP 401)"));
    let ask = ask_for(&f, &[]);
    let got = f.read(&ask);
    assert_eq!(f.calls.len(), 2);
    assert!(got.stats.stopped.as_deref().unwrap().contains("gh: Bad credentials (HTTP 401)"), "{:?}", got.stats);
    assert!(got.repos["acme/app"].missed.is_some());

    let spent = r#"{"data":null,"errors":[{"type":"RATE_LIMIT","message":"API rate limit exceeded for user ID 1."}]}"#;
    let mut calls = 0;
    let got = read(&ask, &mut |_| {
        calls += 1;
        Ok(spent.as_bytes().to_vec())
    });
    assert_eq!(calls, 1);
    assert!(got.stats.stopped.as_deref().unwrap().contains("rate limit is spent"));
}

/// Once GitHub's rate limit runs low the read stops calling and says so; the PRs it did not read stay unread.
#[test]
fn a_low_rate_limit_halts_the_read_and_says_so() {
    let mut f = fake().repo("acme/app", (1..=3).map(open_pr).collect());
    f.remaining = RATE_RESERVE;
    let ask = ask_for(&f, &[]);
    let got = f.read(&ask);
    assert_eq!(f.calls.len(), 1, "the list only");
    assert!(got.stats.stopped.is_none(), "a halt is not a failure");
    assert!(got.stats.notes.iter().any(|n| n.contains("rate limit is low")), "{:?}", got.stats.notes);
    assert!(got.stats.notes.iter().any(|n| n.contains("3 PRs wait for the next sync")), "{:?}", got.stats.notes);
    assert!(got.repos["acme/app"].missed.is_some());
}

/// An open PR whose base branch moved, or whose CI was still settling, is read again though it did not change.
#[test]
fn a_moved_base_or_settling_ci_reads_an_unchanged_pr_again() {
    let mut f = fake().repo("acme/app", vec![open_pr(1), open_pr(2), FakePr { base: "release", ..open_pr(3) }]);
    let mut ask = ask_for(&f, &all_stored(&f));
    f.tips.insert(("acme/app".into(), "main".into()), "tip1".into());
    ask.known.get_mut(&url("acme/app", 3)).unwrap().settling = true;
    let got = f.read(&ask);
    assert_eq!(f.detail_calls(), vec![vec![1, 2, 3]]);
    assert_eq!(got.repos["acme/app"].bases.get("main").map(String::as_str), Some("tip1"));
    assert!(got.unchanged.is_empty());
}

/// A detail call GitHub times out on, as `gh` returns it (GraphQL's timeout message, or an HTML 502 page, with a
/// non-zero exit), is read again in halves.
#[test]
fn a_detail_call_github_times_out_on_is_read_in_halves() {
    for html in [false, true] {
        let mut f = fake().repo("acme/app", (1..=4).map(open_pr).collect());
        (f.slow_over, f.slow_html) = (Some(2), html);
        let ask = ask_for(&f, &[]);
        let got = f.read(&ask);
        assert_eq!(f.detail_calls().len(), 3, "four, then two and two");
        assert_eq!(got.stats.detailed, 4, "{:?}", got.stats);
        assert!(got.stats.stopped.is_none());
        assert!(got.stats.notes.iter().any(|n| n.contains("read again in halves")), "{:?}", got.stats.notes);
    }
}

/// A PR GitHub times out on even alone fails by itself; a second in a row stops the read as GitHub failing.
#[test]
fn a_pr_timing_out_alone_fails_by_itself_and_two_in_a_row_stop_the_read() {
    let mut f = fake().repo("acme/app", (1..=4).map(open_pr).collect());
    f.slow_over = Some(0);
    let ask = ask_for(&f, &[]);
    let got = f.read(&ask);
    assert_eq!(f.detail_calls(), vec![vec![1, 2, 3, 4], vec![1, 2], vec![1], vec![2]]);
    assert_eq!(got.unread.len(), 2);
    assert!(got.stats.stopped.as_deref().unwrap().contains("keeps timing out"), "{:?}", got.stats);

    let mut f = fake().repo("acme/app", (1..=4).map(open_pr).collect());
    f.slow_over = Some(1);
    f.never = vec![1];
    let got = f.read(&ask);
    assert!(got.stats.stopped.is_none(), "one timeout and one refusal: {:?}", got.stats);
    assert_eq!(got.stats.detailed, 3);
}

/// A full refresh too big for one sync goes on at the next, the longest unread first, so every open PR is read in
/// full within ceil(250 / 160) syncs.
#[test]
fn a_full_refresh_reaches_every_open_pr_across_syncs() {
    let mut f = fake().repo("acme/app", (1..=250).map(open_pr).collect());
    let mut ask = ask_for(&f, &all_stored(&f));
    ask.refresh_before = Some(at(-60));
    let first = f.read(&ask);
    assert!(!first.refreshed && first.stats.detailed > 100, "{:?}", first.stats);
    let mut read: BTreeMap<String, ()> = BTreeMap::new();
    for (_, p) in first.resp.data.as_ref().unwrap().prs() {
        read.insert(p.url.clone(), ());
        ask.known.get_mut(&p.url).unwrap().read_at = Some(at(0));
    }
    let second = f.read(&ask);
    assert!(second.refreshed, "{:?}", second.stats);
    for (_, p) in second.resp.data.as_ref().unwrap().prs() {
        assert!(read.insert(p.url.clone(), ()).is_none(), "a PR refreshed twice before every PR was: {}", p.url);
    }
    assert_eq!(read.len(), 250);
}

/// A full sync's refresh that a low rate limit cuts short leaves no change unread: the repo still counts as read.
#[test]
fn a_full_refresh_cut_short_does_not_hold_the_watermark() {
    let mut f = fake().repo("acme/app", (1..=3).map(open_pr).collect());
    f.remaining = RATE_RESERVE;
    let mut ask = ask_for(&f, &all_stored(&f));
    ask.refresh_before = Some(at(0));
    let got = f.read(&ask);
    assert_eq!(f.calls.len(), 1);
    assert!(got.stats.notes.iter().any(|n| n.contains("3 PRs wait")), "{:?}", got.stats.notes);
    assert!(got.repos["acme/app"].missed.is_none());
}

/// A PR a wait watches is read in full though the list shows it unchanged; a PR backing off is left alone, and one
/// due again is read by number though the list does not name it.
#[test]
fn watched_prs_and_due_retries_are_read_and_backing_off_ones_are_not() {
    let mut f = fake().repo("acme/app", (1..=3).map(open_pr).collect());
    f.repos.get_mut("acme/app").unwrap().push(FakePr { state: "MERGED", ..open_pr(9) });
    let mut ask = ask_for(&f, &all_stored(&f));
    ask.repos[0].done_since = at(0);
    ask.watched.insert(url("acme/app", 1));
    ask.backoff.insert(url("acme/app", 2));
    ask.retry.push(Retry { url: url("acme/app", 9), repo: "acme/app".into(), number: 9 });
    let got = f.read(&ask);
    assert_eq!(f.detail_calls(), vec![vec![9, 1]]);
    assert_eq!(got.unchanged, vec![url("acme/app", 3)]);
    assert!(got.stats.notes.iter().any(|n| n.contains("1 PRs GitHub could not read wait")), "{:?}", got.stats.notes);
}
