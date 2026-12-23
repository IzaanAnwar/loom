//! Who presses merge on a ready PR: the owner, unless his setting gives its repo to agents (`AGENT_REPOS`) or he hands
//! that one PR to the session that holds it. Each grant binds what he confirmed by identity (`Confirmation`): a repo
//! by GitHub's id, a PR by GitHub's node id, a session by its whole id. A later rename, an alias change, a repo or PR
//! that takes the same name, or another session under the same name, gets nothing.

use std::collections::BTreeMap;

use serde_json::json;

use super::super::proven::{self, Confirmation, Proven};
use super::super::settings::list;
use super::super::{Ctx, emit};
use super::Merger;
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{EventQuery, PrQuery, Reader, Tx};

/// The repos whose ready PRs their agents merge: each `owner/name@id` (GitHub's id for it), comma separated, or `*`
/// for every repo. The owner merges every other repo's.
pub const AGENT_REPOS: &str = "merge.agent_repos";
const CONTEXT_CHARS: usize = 500;

/// GitHub's ids for repos, by lower-case `owner/name`.
pub type RepoIds = BTreeMap<String, i64>;

/// GitHub's ids for the repos a grant names, as loom reads them before the owner confirms: `known` from the PRs it
/// synced, and the repos it synced none of, whose id GitHub itself gives (`complete`).
#[derive(Debug)]
pub struct GrantIds {
    pub known: RepoIds,
    pub unknown: Vec<String>,
}

impl GrantIds {
    /// The ids of every repo the grant names: the unknown ones from `ask_github` (`gh::repo_id` outside tests). Call it
    /// outside any transaction: it may wait on GitHub.
    pub fn complete(mut self, ask_github: impl Fn(&str) -> Result<i64>) -> Result<RepoIds> {
        for full in self.unknown {
            let id = ask_github(&full)?;
            self.known.insert(full.to_ascii_lowercase(), id);
        }
        Ok(self.known)
    }
}

/// The ids loom has for the repos `value` grants (`GrantIds`).
pub fn grant_ids(r: &dyn Reader, cfg: &Config, value: &str) -> Result<GrantIds> {
    let synced = synced_repo_ids(r)?;
    let mut ids = GrantIds { known: RepoIds::new(), unknown: Vec::new() };
    for full in granted_repos(cfg, value)? {
        match synced.get(&full.to_ascii_lowercase()) {
            Some(id) => ids.known.insert(full.to_ascii_lowercase(), *id),
            None => {
                ids.unknown.push(full);
                None
            }
        };
    }
    Ok(ids)
}

/// GitHub's id for each repo of a PR loom synced, as the newest sync read it.
pub fn synced_repo_ids(r: &dyn Reader) -> Result<RepoIds> {
    let mut prs = r.prs(&PrQuery::default())?;
    prs.sort_by_key(|p| p.synced_at);
    Ok(prs.into_iter().filter_map(|p| Some((p.repo.to_ascii_lowercase(), p.detail.repo_id?))).collect())
}

/// The ids a stored or confirmed grant (`owner/name@id,...`) names.
fn ids_in(grant: &str) -> RepoIds {
    let pairs = grant.split(',').filter_map(|x| x.trim().split_once('@'));
    pairs.filter_map(|(name, id)| Some((name.to_ascii_lowercase(), id.parse().ok()?))).collect()
}

/// The repos `value` grants by name, each as its canonical `owner/name`: a key or name resolved through `[gh.repos]`
/// now and never again. `*` and an id after `@` are no names; any other pattern is refused, as a grant names repos.
fn granted_repos(cfg: &Config, value: &str) -> Result<Vec<String>> {
    let names = value.split(',').map(|x| x.trim().split('@').next().unwrap_or_default().trim());
    let names: Vec<&str> = names.filter(|x| !x.is_empty() && *x != "*").collect();
    if let Some(pattern) = names.iter().find(|x| x.contains(['*', '?', '['])) {
        return Err(Error::usage(format!(
            "{pattern} is a pattern: name each repo (owner/name or its [gh.repos] key), or write * alone for every repo"
        )));
    }
    names.into_iter().map(|name| canonical_name(cfg, name)).collect()
}

fn canonical_name(cfg: &Config, name: &str) -> Result<String> {
    if name.contains('/') {
        return cfg.gh.repo_full(name);
    }
    let (key, _) = cfg
        .gh
        .resolve(name)
        .ok_or_else(|| Error::usage(format!("{name} is no repo in [gh.repos]: name it as owner/name")))?;
    cfg.gh.repo_full(&cfg.gh.repos[&key])
}

/// `value` as loom stores the grant: `*` when one of its entries is exactly `*`, else each repo as `owner/name@id` with
/// GitHub's id from `ids`, sorted, without repeats. Any other pattern is refused: a grant names repos.
pub fn canonical_repos(cfg: &Config, value: &str, ids: &RepoIds) -> Result<String> {
    let repos = granted_repos(cfg, value)?;
    if value.split(',').any(|x| x.trim() == "*") {
        return Ok("*".to_string());
    }
    let mut out: Vec<String> = repos
        .into_iter()
        .map(|full| match ids.get(&full.to_ascii_lowercase()) {
            Some(id) => Ok(format!("{full}@{id}")),
            None => Err(Error::usage(format!(
                "loom doesn't know GitHub's id for {full}: check the name, then run it again where GitHub is reachable"
            ))),
        })
        .collect::<Result<_>>()?;
    out.sort();
    out.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    Ok(out.join(","))
}

/// The canonical `owner/name` of the one repo `name` names (a key, a name or `owner/name`).
pub fn repo_name(cfg: &Config, name: &str) -> Result<String> {
    match granted_repos(cfg, name)?.as_slice() {
        [one] => Ok(one.clone()),
        _ => Err(Error::usage(format!("{name} names no one repo: name it as owner/name or its [gh.repos] key"))),
    }
}

/// How the owner's words mark a repo whose name now belongs to another GitHub repo.
pub const ANOTHER_REPO: &str = "now another GitHub repo by that name";

/// "1 repo", "3 repos".
pub fn repo_count(n: usize) -> String {
    match n {
        1 => "1 repo".into(),
        n => format!("{n} repos"),
    }
}

/// loom's words for the grant changing from `before` to `after` (both as stored, `canonical_repos`): what it does,
/// naming each repo it adds or takes away, and how many it grants then.
pub fn change_words(before: &str, after: &str) -> String {
    let (before, after) = (before.trim(), after.trim());
    if after == "*" {
        return "Let agents merge ready PRs in every repo".to_string();
    }
    let d = list::diff(before, after, list::By::Name);
    let shown = |entries: &[&str]| entries.iter().map(|e| proven::shown(list::name(e))).collect::<Vec<_>>().join(", ");
    if d.count == 0 {
        return "Merge every ready PR yourself (agents merge none)".to_string();
    }
    match before {
        "" => return format!("Let agents merge ready PRs in {} (you merge the rest)", shown(&d.added)),
        "*" => {
            return format!(
                "Let agents merge ready PRs only in {} (no longer every repo; you merge the rest)",
                shown(&d.added)
            );
        }
        _ => {}
    }
    let mut gained: Vec<String> = d.added.iter().map(|e| proven::shown(list::name(e))).collect();
    gained.extend(d.replaced.iter().map(|(_, e)| format!("{} ({ANOTHER_REPO})", proven::shown(list::name(e)))));
    let (gained, removed, n) = (gained.join(", "), shown(&d.removed), repo_count(d.count));
    match (gained.is_empty(), removed.is_empty()) {
        (false, false) => format!(
            "Let agents also merge ready PRs in {gained}, and stop them in {removed} ({n} in all; you merge the rest)"
        ),
        (false, true) => format!("Let agents also merge ready PRs in {gained} ({n} in all; you merge the rest)"),
        (true, false) => format!("Stop agents merging ready PRs in {removed} ({n} left; you merge the rest)"),
        (true, true) => format!("Keep agents merging ready PRs in the same {n} (nothing changes)"),
    }
}

/// Who presses merge on `pr` by the owner's setting: its agent in a repo he gave agents (the same GitHub repo, by
/// id), else the owner. Under full throttle its agent also merges in the owner's own repos (`throttle::covers`).
pub fn merger(r: &dyn Reader, cfg: &Config, pr: &Pr, now: Ts) -> Result<Merger> {
    let grant = super::super::settings::get(r, cfg, AGENT_REPOS)?;
    let all = grant.trim() == "*";
    let given = pr.detail.repo_id.is_some_and(|id| ids_in(&grant).get(&pr.repo.to_ascii_lowercase()) == Some(&id));
    let throttled = super::super::throttle::covers(r, pr, now)?;
    Ok(if all || given || throttled { Merger::Agent } else { Merger::Owner })
}

/// GitHub's node id for `pr`, which binds the owner's word to it: another PR that later takes its URL never has it.
fn node_id(pr: &Pr) -> Result<&str> {
    pr.detail.node_id.as_deref().ok_or_else(|| {
        Error::refused(format!(
            "loom hasn't read GitHub's id for {} yet, so nothing can be bound to it: run `loom sync gh`, then this again",
            pr.url
        ))
    })
}

/// The session the owner handed `pr` to: the latest handover's, when it was for this very PR (its node id).
pub fn handed_to(r: &dyn Reader, pr: &Pr) -> Result<Option<String>> {
    let q = EventQuery {
        kinds: vec![ty::PR_HANDED_OVER.into()],
        subject: Some(pr.url.clone()),
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    let Some(latest) = r.events(&q)?.into_iter().next() else { return Ok(None) };
    let same_pr = latest.data.get("pr_id").and_then(|v| v.as_str()) == pr.detail.node_id.as_deref();
    Ok(latest.data.get("session").and_then(|v| v.as_str()).filter(|_| same_pr).map(str::to_string))
}

/// Who merges `pr` as its owner line sees it: its agent when the setting or a handover gives it one.
pub(super) fn line_merger(r: &dyn Reader, cfg: &Config, pr: &Pr, now: Ts) -> Result<Merger> {
    match merger(r, cfg, pr, now)? {
        Merger::Owner if handed_to(r, pr)?.is_none() => Ok(Merger::Owner),
        _ => Ok(Merger::Agent),
    }
}

/// A handover of one PR as the owner would confirm it now.
#[derive(Debug)]
pub struct Handover {
    /// The session that would merge it: an agent's own, or the one holding the PR when the owner hands it over himself.
    pub session: String,
    /// loom's words name that session and the PR (`owner/name#N`); its identity is the PR's node id and the session's
    /// whole id.
    pub confirmation: Confirmation,
}

/// The handover of the PR at `url` as `ctx` would make it. Refused when loom doesn't know which session would merge
/// it: the owner is never shown words that don't say who.
pub fn handover(r: &dyn Reader, ctx: &Ctx, url: &str) -> Result<Handover> {
    let pr = r.pr(url)?.ok_or_else(|| Error::not_found("PR", url))?;
    let full = format!("{}#{}", pr.repo, pr.number);
    let session = match ctx.is_human() {
        true => super::super::claim::owner(r, ctx.now, ClaimKind::Pr, url)?.map(|o| o.claim.session_id),
        false => ctx.session_id.clone(),
    };
    let known = match session.as_deref() {
        Some(s) => r.session(s)?.is_some(),
        None => false,
    };
    let Some(session) = session.filter(|_| known) else {
        return Err(Error::refused(format!(
            "loom can't tell which session would merge {full}, so it shows the owner nothing to confirm: hand it \
             over from that session (`loom room who`)"
        )));
    };
    let who = session_handle(r, ctx, &session)?;
    let confirmation = Confirmation {
        words: format!("Let {who} merge {full} when its checks pass"),
        identity: format!("PR {} to session {session}", node_id(&pr)?),
    };
    Ok(Handover { session, confirmation })
}

/// How the owner's words name `session`: its room handle (the caller's subagent with it, when it is the caller's) and
/// the start of its id, as in "Kaze/builder-2 (session 5f0c8a2e)".
fn session_handle(r: &dyn Reader, ctx: &Ctx, session: &str) -> Result<String> {
    let member = super::super::msg::Member { session: session.to_string(), agent: None };
    let member = match ctx.session_id.as_deref() == Some(session) {
        true => super::super::msg::me(r, ctx)?.unwrap_or(member),
        false => member,
    };
    let short: String = session.chars().take(8).collect();
    Ok(format!("{} (session {short})", super::super::msg::handle(r, &member)?))
}

/// Records the owner's "merge it" for the PR at `url`, as he confirmed it (`handover`): that session merges that PR
/// once ready, whatever new commits come, and no other. A handover already naming that session adds nothing.
pub fn hand_over(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    url: &str,
    context: &str,
    confirmed: &Confirmation,
    proven: Option<&Proven>,
) -> Result<Option<Event>> {
    let context = context.trim();
    if context.chars().count() > CONTEXT_CHARS {
        return Err(Error::usage(format!("--context is at most {CONTEXT_CHARS} characters")));
    }
    let pr = tx.pr(url)?.ok_or_else(|| Error::not_found("PR", url))?;
    if !matches!(pr.state, PrState::Open | PrState::Draft) {
        return Err(Error::refused(format!("{url} is {}: nothing to hand over", pr.state)));
    }
    refuse_others(ctx.cfg, &pr)?;
    let Handover { session, confirmation: now } = handover(&*tx, ctx, &pr.url)?;
    let owner = proven::owner_confirmed(ctx, confirmed, &now, proven)?;
    if handed_to(&*tx, &pr)?.as_deref() == Some(session.as_str()) {
        return Ok(None);
    }
    let ev = owner.event(ty::PR_HANDED_OVER).work(pr.work_id.as_deref()).subject(pr.url.clone());
    let data =
        json!({"context": context, "session": session, "pr_id": node_id(&pr)?, "proof": proven.map(Proven::prompt)});
    let recorded = emit(tx, &owner, ev.data(data))?;
    super::settle(tx, ctx, url)?;
    Ok(recorded)
}

/// Someone else's PR is theirs to merge, in every mode.
pub(super) fn refuse_others(cfg: &Config, pr: &Pr) -> Result<()> {
    if pr.author_id.as_deref() == Some(cfg.me.id.as_str()) {
        return Ok(());
    }
    Err(Error::refused(format!(
        "{} was written by {}: read-only here, loom never merges it",
        pr.url,
        pr.author_id.as_deref().unwrap_or("someone else")
    )))
}
