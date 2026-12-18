//! The feed as people read it (`/api/feed`, `loom feed`): a page of `feed` rows, newest first, each one line in
//! plain words with what it links to. Lines are composed here, once, for the board and the terminal.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::msg::{Member, handle};
use super::{Ctx, people};
use crate::clock::Ts;
use crate::domain::feed::KINDS;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{FeedQuery, Reader};

pub const PAGE: usize = 50;
pub const PAGE_MAX: usize = 200;

/// `/api/feed`'s query and `loom feed`'s flags.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct FeedFilter {
    pub work: Option<String>,
    /// A `[gh.repos]` key, a repo name or `owner/name`.
    pub repo: Option<String>,
    pub person: Option<String>,
    pub session: Option<String>,
    /// One kind, or several separated by commas.
    pub kind: Option<String>,
    /// The `next` of the previous page.
    pub before: Option<String>,
    /// Only lines at or after this, so a read stops there instead of filtering a page after it.
    pub since: Option<Ts>,
    /// Only lines changed by an event after this seq (a live client's refresh).
    pub changed_after: Option<i64>,
    pub limit: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Feed {
    pub at: Ts,
    /// The newest event seq when read: stream from it.
    pub seq: i64,
    pub rows: Vec<FeedLine>,
    /// The cursor of the next (older) page; null on the last.
    pub next: Option<String>,
    /// What the filters offer: the `[gh.repos]` keys, the people, the sessions of the last week.
    pub filters: Filters,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Filters {
    pub repos: Vec<String>,
    pub people: Vec<Named>,
    pub sessions: Vec<Named>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Named {
    pub id: String,
    pub name: String,
}

const SESSIONS_FOR: std::time::Duration = std::time::Duration::from_secs(7 * 86_400);

fn filters(r: &dyn Reader, ctx: &Ctx) -> Result<Filters> {
    Ok(Filters {
        repos: ctx.cfg.gh.repos.keys().cloned().collect(),
        people: people::people(ctx.cfg).into_iter().map(|p| Named { id: p.id, name: p.name }).collect(),
        sessions: r
            .sessions_since(ctx.now.minus(SESSIONS_FOR))?
            .into_iter()
            .map(|s| Named { name: super::msg::session_label(&s), id: s.id })
            .collect(),
    })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FeedLine {
    pub id: String,
    pub at: Ts,
    /// The event that made the line.
    pub seq: i64,
    /// The newest event that changed it: for a stage line, the change that moved the item to where the line ends.
    pub upd_seq: i64,
    pub kind: String,
    pub verb: String,
    /// The line in plain words.
    pub text: String,
    pub outcome: Option<String>,
    /// The `[gh.repos]` key (`app`), else the repo's name.
    pub repo: Option<String>,
    pub branch: Option<String>,
    pub pr: Option<FeedPr>,
    pub works: Vec<WorkRef>,
    pub person: Option<String>,
    /// Who did it, as people say it: a session or subagent (`Kaze/builder-2`), a person, or GitHub.
    pub who: String,
    pub session_id: Option<String>,
    pub run_id: Option<String>,
    /// Where the line leads: the run, the PR, the deploy, the release or decision page.
    pub url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FeedPr {
    pub url: String,
    pub number: i64,
    pub title: Option<String>,
    pub state: PrState,
}

fn cursor(r: &FeedRow) -> String {
    format!("{}|{}", r.at, r.id)
}

fn parse_cursor(s: &str) -> Result<(Ts, String)> {
    let (at, id) = s.split_once('|').ok_or_else(|| Error::usage(format!("not a feed cursor: {s:?}")))?;
    Ok((at.parse().map_err(|_| Error::usage(format!("not a feed cursor: {s:?}")))?, id.to_string()))
}

/// The repo as `owner/name`, from a key, a name, a short name or `owner/name`.
pub fn repo_full(ctx: &Ctx, s: &str) -> Result<String> {
    if s.contains('/') {
        return Ok(s.to_string());
    }
    let (key, _) = ctx
        .cfg
        .gh
        .resolve_service(s)
        .ok_or_else(|| Error::usage(format!("not a repo in loom.toml [gh.repos]: {s}")))?;
    ctx.cfg.gh.repo_full(&ctx.cfg.gh.repos[&key])
}

pub fn query(ctx: &Ctx, f: &FeedFilter) -> Result<FeedQuery> {
    let kinds: Vec<String> = f
        .kind
        .iter()
        .flat_map(|k| k.split(','))
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(|k| {
            if KINDS.contains(&k) {
                Ok(k.to_string())
            } else {
                Err(Error::usage(format!("not a feed kind: {k} (one of {})", KINDS.join(", "))))
            }
        })
        .collect::<Result<_>>()?;
    Ok(FeedQuery {
        before: f.before.as_deref().map(parse_cursor).transpose()?,
        since: f.since,
        changed_after: f.changed_after,
        kinds,
        work_id: f.work.clone().filter(|s| !s.is_empty()),
        repo: f.repo.as_deref().filter(|s| !s.is_empty()).map(|s| repo_full(ctx, s)).transpose()?,
        person: f.person.clone().filter(|s| !s.is_empty()),
        session_id: f.session.clone().filter(|s| !s.is_empty()),
        limit: Some(f.limit.unwrap_or(PAGE).clamp(1, PAGE_MAX) + 1),
        ..Default::default()
    })
}

pub fn page(r: &dyn Reader, ctx: &Ctx, f: &FeedFilter) -> Result<Feed> {
    let q = query(ctx, f)?;
    let want = q.limit.unwrap_or(PAGE + 1) - 1;
    let mut rows = r.feed(&q)?;
    let next = (rows.len() > want).then(|| cursor(&rows[want - 1]));
    rows.truncate(want);
    let mut names = Names { r, ctx, who: BTreeMap::new(), works: BTreeMap::new() };
    let rows = rows.iter().map(|row| names.line(row)).collect::<Result<_>>()?;
    Ok(Feed { at: ctx.now, seq: r.last_seq()?, rows, next, filters: filters(r, ctx)? })
}

/// The lines of one query without the page's filters and cursor: a status card's "what changed".
pub fn lines(r: &dyn Reader, ctx: &Ctx, f: &FeedFilter) -> Result<Vec<FeedLine>> {
    let q = query(ctx, f)?;
    let rows = r.feed(&q)?;
    let mut names = Names { r, ctx, who: BTreeMap::new(), works: BTreeMap::new() };
    rows.iter().map(|row| names.line(row)).collect()
}

/// Every line of one query back to `since`, newest first, read a page at a time with the page cursor so none is
/// left out however many there are.
pub fn lines_back_to(r: &dyn Reader, ctx: &Ctx, f: &FeedFilter, since: Ts) -> Result<Vec<FeedLine>> {
    let mut q = query(ctx, &FeedFilter { since: Some(since), before: None, limit: Some(PAGE_MAX), ..f.clone() })?;
    let mut names = Names { r, ctx, who: BTreeMap::new(), works: BTreeMap::new() };
    let mut lines = Vec::new();
    loop {
        let mut rows = r.feed(&q)?;
        let more = rows.len() > PAGE_MAX;
        rows.truncate(PAGE_MAX);
        for row in &rows {
            lines.push(names.line(row)?);
        }
        match rows.last().filter(|_| more) {
            Some(last) => q.before = Some((last.at, last.id.clone())),
            None => return Ok(lines),
        }
    }
}

struct Names<'a, 'c> {
    r: &'a dyn Reader,
    ctx: &'a Ctx<'c>,
    who: BTreeMap<(Option<String>, Option<String>), Option<String>>,
    works: BTreeMap<String, Option<WorkRef>>,
}

fn s<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn n(v: &Value, key: &str) -> Option<u64> {
    v.get(key).and_then(Value::as_u64)
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(7)]
}

fn stage_word(s: &str) -> &str {
    match s {
        "in_pr" => "in PR",
        "on_qa" => "on QA",
        "qa_verified" => "QA verified",
        "in_prod" => "in prod",
        other => other,
    }
}

fn evidence_word(kind: &str) -> String {
    match kind {
        "qa_verified" => "QA verification".into(),
        "ci" => "CI run".into(),
        "test" => "test run".into(),
        "manual" => "manual check".into(),
        "release" => "release check".into(),
        other => other.replace('_', " "),
    }
}

fn plural(n: u64, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

impl Names<'_, '_> {
    fn repo_label(&self, full: &str) -> String {
        let name = full.rsplit('/').next().unwrap_or(full);
        self.ctx.cfg.gh.resolve(full).map(|(k, _)| k).unwrap_or_else(|| name.to_string())
    }

    fn session_handle(&mut self, session: Option<&str>, run: Option<&str>) -> Result<Option<String>> {
        let key = (session.map(str::to_string), run.map(str::to_string));
        if let Some(h) = self.who.get(&key) {
            return Ok(h.clone());
        }
        let h = match session {
            Some(sid) => {
                let agent = match run {
                    Some(id) => self.r.run(id)?.filter(|x| x.kind != RunKind::Session).and_then(|x| x.agent_id),
                    None => None,
                };
                Some(handle(self.r, &Member { session: sid.to_string(), agent })?)
            }
            None => None,
        };
        self.who.insert(key, h.clone());
        Ok(h)
    }

    fn person_name(&self, id: &str) -> String {
        people::people(self.ctx.cfg).into_iter().find(|p| p.id == id).map(|p| p.name).unwrap_or_else(|| id.to_string())
    }

    fn work(&mut self, id: &str) -> Result<Option<WorkRef>> {
        if !self.works.contains_key(id) {
            let w = self.r.work(id)?.map(|w| WorkRef::from(&w));
            self.works.insert(id.to_string(), w);
        }
        Ok(self.works[id].clone())
    }

    fn line(&mut self, row: &FeedRow) -> Result<FeedLine> {
        let who = match self.session_handle(row.session_id.as_deref(), row.run_id.as_deref())? {
            Some(h) => h,
            None => match &row.person {
                Some(p) => self.person_name(p),
                None if row.actor_id.starts_with("service:") => "GitHub".into(),
                None => row.actor_id.clone(),
            },
        };
        let pr = match &row.pr_url {
            Some(url) => {
                self.r.pr(url)?.map(|p| FeedPr { url: p.url, number: p.number, title: p.title, state: p.state })
            }
            None => None,
        };
        let mut works = Vec::new();
        for id in &row.works {
            works.extend(self.work(id)?);
        }
        let repo = row.repo.as_deref().map(|r| self.repo_label(r));
        let pr_label = match (&repo, &pr, n(&row.data, "number")) {
            (Some(r), Some(p), _) => format!("{r} #{}", p.number),
            (Some(r), None, Some(num)) => format!("{r} #{num}"),
            _ => "a PR".into(),
        };
        let title = pr.as_ref().and_then(|p| p.title.clone());
        let titled = |base: String| match &title {
            Some(t) => format!("{base}: {t}"),
            None => base,
        };
        let d = &row.data;
        let first_work = row.works.first().cloned().unwrap_or_else(|| "an item".into());
        let mut url = pr.as_ref().map(|p| p.url.clone());
        let text = match (row.kind.as_str(), row.verb.as_str()) {
            ("push", "tagged") => format!("{who} pushed tag {}", row.branch.as_deref().unwrap_or("?")),
            ("push", _) => {
                let count = n(d, "count").unwrap_or(0);
                let to = row.branch.as_deref().unwrap_or("?");
                if let (Some(repo), Some(last)) = (
                    &row.repo,
                    d.get("commits").and_then(Value::as_array).and_then(|c| c.last()).and_then(|c| s(c, "sha")),
                ) && pr.is_none()
                {
                    url = Some(format!("https://github.com/{repo}/commit/{last}"));
                }
                match count {
                    0 => format!("{who} pushed to {to}"),
                    c => format!("{who} pushed {} to {to}", plural(c, "commit")),
                }
            }
            ("pr", "opened") => titled(format!("{who} opened {pr_label}")),
            ("pr", "ready") => format!("{pr_label} is ready for review"),
            ("pr", "closed") => format!("{pr_label} closed without merging"),
            ("pr", "merged") => {
                let mut t = match s(d, "base") {
                    Some(b) => format!("{pr_label} merged into {b}"),
                    None => format!("{pr_label} merged"),
                };
                for run in d.get("runs").and_then(Value::as_array).into_iter().flatten() {
                    let ok = run.get("ok").and_then(Value::as_bool).unwrap_or(false);
                    let mark = if ok { "✓" } else { "✗" };
                    match s(run, "kind") {
                        Some("qa") => t.push_str(&format!(" → QA deploy {mark}")),
                        Some("e2e") => t.push_str(&format!(" → E2E run {mark}")),
                        _ if !ok => t.push_str(&format!(" → {} {mark}", s(run, "workflow").unwrap_or("check"))),
                        _ => {}
                    }
                }
                titled(t)
            }
            ("pr", verb) => format!("Review: {verb} {pr_label}"),
            ("ci", verb) => {
                let (passed, total) = (n(d, "passed").unwrap_or(0), n(d, "total").unwrap_or(0));
                let at = s(d, "head_sha").map(|h| format!(" at {}", short(h))).unwrap_or_default();
                let e2e = d
                    .get("e2e")
                    .filter(|e| !e.is_null())
                    .map(|e| format!(" · E2E {}/{}", n(e, "passed").unwrap_or(0), n(e, "total").unwrap_or(0)))
                    .unwrap_or_default();
                url = pr.as_ref().map(|p| format!("{}/checks", p.url));
                if verb == "passed" {
                    format!("CI passed on {pr_label}{at}: {passed}/{total} checks{e2e}")
                } else {
                    let failed: Vec<&str> = d
                        .get("failed")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .take(3)
                        .collect();
                    format!("CI failed on {pr_label}{at}: {}{e2e} ({passed}/{total} passed)", failed.join(", "))
                }
            }
            ("deploy", _) => {
                url = s(d, "url").map(str::to_string);
                let mark = if row.outcome.as_deref() == Some("ok") {
                    "deployed to prod ✓"
                } else {
                    "prod deploy failed ✗"
                };
                format!("{} {} {mark}", repo.as_deref().unwrap_or("?"), s(d, "tag").unwrap_or("?"))
            }
            ("release", "recorded") => {
                url = Some("/releases".into());
                let tags: Vec<String> = d
                    .get("tags")
                    .and_then(Value::as_object)
                    .map(|m| m.iter().map(|(k, v)| format!("{k} {}", v.as_str().unwrap_or(""))).collect())
                    .unwrap_or_default();
                let id = s(d, "release").unwrap_or("a release");
                let line = if d.get("detected").and_then(Value::as_bool) == Some(true) {
                    format!("{id} detected in prod from its passing deploy: {}", tags.join(", "))
                } else {
                    format!("{who} recorded {id} for prod: {}", tags.join(", "))
                };
                if super::truth::Truth::read(self.r)?.checks_missing.iter().any(|m| m == id) {
                    format!("{line} · prod checks missing")
                } else {
                    line
                }
            }
            ("release", "verified") => {
                url = Some("/releases".into());
                format!("{who} verified {} in prod", s(d, "release").unwrap_or("a release"))
            }
            ("release", _) => {
                format!(
                    "{who} installed {} at {}",
                    repo.as_deref().unwrap_or("?"),
                    s(d, "sha").map(short).unwrap_or("?")
                )
            }
            ("stage", to) => {
                url = Some(format!("/work/{first_work}"));
                match s(d, "from") {
                    Some(from) => format!("{first_work} moved from {} to {}", stage_word(from), stage_word(to)),
                    None => format!("{first_work} moved to {}", stage_word(to)),
                }
            }
            ("evidence", kind) => {
                url = Some(format!("/work/{first_work}"));
                let how = if row.outcome.as_deref() == Some("ok") { "a passing" } else { "a failing" };
                format!("{who} recorded {how} {} on {first_work}", evidence_word(kind))
            }
            ("decision", verb) => {
                let id = s(d, "decision").unwrap_or("?");
                url = Some(format!("/decisions/{id}"));
                let what = self.r.decision(id)?.map(|x| x.what).unwrap_or_default();
                match verb {
                    "asked" => format!("{who} asked the owner ({id}): {what}"),
                    "answered" => format!("{who} answered {id}: {}", s(d, "answer").unwrap_or(&what)),
                    _ => format!("{who} dropped {id}: {what}"),
                }
            }
            ("room", verb) => {
                url = Some("/room".into());
                let text = s(d, "text").unwrap_or("");
                match (verb, s(d, "to")) {
                    ("pinned", _) => format!("{who} pinned: {text}"),
                    ("shared", _) => format!("{who} shared {text}"),
                    (v, Some(to)) => format!("{who} {v} {to}: {text}"),
                    (v, None) => format!("{who} {v}: {text}"),
                }
            }
            (kind, verb) => format!("{who} {verb} ({kind})"),
        };
        if url.is_none() && row.session_id.is_some() {
            url = row.run_id.as_ref().map(|r| format!("/runs/{r}"));
        }
        Ok(FeedLine {
            id: row.id.clone(),
            at: row.at,
            seq: row.seq,
            upd_seq: row.upd_seq,
            kind: row.kind.clone(),
            verb: row.verb.clone(),
            text,
            outcome: row.outcome.clone(),
            repo,
            branch: row.branch.clone(),
            pr,
            works,
            person: row.person.clone(),
            who,
            session_id: row.session_id.clone(),
            run_id: row.run_id.clone(),
            url,
        })
    }
}
