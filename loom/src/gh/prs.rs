//! The whole sync's PR read, in two passes. A light list names every open PR of each repo and the PRs closed or
//! merged since that repo's last full read. Only PRs that changed, whose CI or mergeability is still settling or
//! whose base branch moved are read again in full, in batches sized to GitHub's per-query limits. Each repo's
//! outcome is its own; a spent rate limit, a sign-in problem or a failed call stops the read and says so.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::de::DeserializeOwned;

use super::PrRead;
use super::client::{self, ListAsk, Page};
use super::node::{Aliased, Data, LightPr, Nodes, RateLimit, RepoList, RepoName, RepoNode, Response, SearchPr};
use crate::clock::Ts;
use crate::domain::model::PrState;

/// Calls stop once GitHub's rate limit has fewer points left than this: other loom calls and the sessions' own
/// `gh` share it.
pub const RATE_RESERVE: u32 = 500;
/// GraphQL calls one sync makes at most.
pub const MAX_CALLS: u32 = 40;
/// Nodes one detail call asks for at most: about four PRs, which GitHub answers in about four seconds. It stops a
/// query at about ten (HTTP 502), and refuses one far bigger as over its resource limits.
pub const DETAIL_NODES: u32 = 2_600;

/// One GraphQL call: the raw body, or why no answer came.
pub type Call<'a> = dyn FnMut(&str) -> std::result::Result<Vec<u8>, String> + 'a;

/// What the read asks for, planned from the stored rows.
#[derive(Clone, Debug, Default)]
pub struct Ask {
    pub repos: Vec<RepoAsk>,
    /// The stored PRs, by URL.
    pub known: BTreeMap<String, Known>,
    /// Read every open PR in full (`sync.full_every`).
    pub full: bool,
}

#[derive(Clone, Debug)]
pub struct RepoAsk {
    /// `owner/name`, as configured.
    pub repo: String,
    /// Done PRs updated since this are listed: the repo's last full read, less the overlap.
    pub done_since: Ts,
    /// The base branches of its stored open PRs, each with its tip at the repo's last full read.
    pub bases: BTreeMap<String, Option<String>>,
}

/// A stored PR, as the list compares it.
#[derive(Clone, Debug)]
pub struct Known {
    pub state: PrState,
    pub head: Option<String>,
    pub updated_at: Option<Ts>,
    pub base: Option<String>,
    /// Its CI or mergeability was still settling when it was read.
    pub settling: bool,
}

/// What the read brought back.
#[derive(Debug, Default)]
pub struct Got {
    /// The PRs read in full, as the sync applies them.
    pub resp: Response,
    /// PRs the list showed unchanged: their rows stand as of this read.
    pub unchanged: Vec<String>,
    /// Each asked repo's outcome, by its configured `owner/name`.
    pub repos: BTreeMap<String, RepoGot>,
    pub stats: PrRead,
    /// A repo or PR GitHub could not read, with its reason.
    pub errors: Vec<String>,
}

impl From<Response> for Got {
    fn from(resp: Response) -> Got {
        Got { resp, ..Default::default() }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RepoGot {
    /// Why the repo was not read in full; none when it was.
    pub missed: Option<String>,
    /// Its base branches' tips, as read now.
    pub bases: BTreeMap<String, String>,
}

/// Lists every repo, then reads in full the PRs that need it.
pub fn read(ask: &Ask, call: &mut Call) -> Got {
    let mut r = Reader { ask, call, got: Got::default(), halt: None };
    for repo in &ask.repos {
        r.got.repos.insert(repo.repo.clone(), RepoGot::default());
    }
    let listed = r.list();
    let wants = r.choose(listed);
    r.details(wants);
    r.got
}

struct Reader<'a, 'c> {
    ask: &'a Ask,
    call: &'a mut Call<'c>,
    got: Got,
    /// Why no further call is made this sync.
    halt: Option<String>,
}

/// A repo's list, while it reads.
struct Listing {
    open: Option<Page>,
    done: Option<Page>,
    bases: Vec<String>,
}

/// A call's answer, or GitHub refusing the whole call as too big or too slow.
enum Reply {
    Answer(Aliased),
    TooBig(String),
}

/// GitHub gave up on a slow query.
fn timed_out(e: &str) -> bool {
    e.contains("HTTP 502") || e.contains("HTTP 504")
}

/// Why a PR is read in full, most pressing first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Why {
    Changed,
    Settling,
    Refresh,
}

#[derive(Clone, Debug)]
struct Want {
    repo: usize,
    number: i64,
    why: Why,
}

impl Reader<'_, '_> {
    /// One call, unless the read halted. A spent rate limit, a sign-in problem, a failed call or an answer that
    /// is not GraphQL stops the read; a rate limit running low halts it. With `split`, a call GitHub timed out on is
    /// refused as too big rather than stopping the read.
    fn ask_github(&mut self, query: &str, split: bool) -> Option<Reply> {
        if self.halt.is_some() {
            return None;
        }
        if self.got.stats.calls >= MAX_CALLS {
            self.halt_with(format!("the sync stops at {MAX_CALLS} GitHub calls"));
            return None;
        }
        self.got.stats.calls += 1;
        let body = match (self.call)(query) {
            Ok(body) => body,
            Err(e) if split && timed_out(&e) => return Some(Reply::TooBig(e)),
            Err(e) => return self.stop(e),
        };
        let answer = match serde_json::from_slice::<Aliased>(&body) {
            Ok(a) if a.data.is_some() || !a.errors.is_empty() => a,
            _ => {
                let text: String = String::from_utf8_lossy(&body).chars().take(200).collect();
                return self.stop(format!("gh api graphql: not a GraphQL answer: {text}"));
            }
        };
        if let Some(e) = answer.errors.iter().find(|e| e.rate_limited()) {
            return self.stop(format!("GitHub's rate limit is spent: {}", e.message));
        }
        let rate = answer.data.as_ref().and_then(|d| d.get("rateLimit")).cloned();
        if let Some(rate) = rate.and_then(|v| serde_json::from_value::<RateLimit>(v).ok()) {
            let s = &mut self.got.stats;
            s.cost += rate.cost;
            s.remaining = Some(rate.remaining);
            s.reset_at = rate.reset_at;
            if rate.remaining < RATE_RESERVE {
                let reset = rate.reset_at.map_or(String::new(), |t| format!(" until {t}"));
                self.halt_with(format!("GitHub's rate limit is low ({} points left{reset})", rate.remaining));
            }
        }
        match answer.errors.iter().find(|e| e.too_big() && e.alias().is_none()) {
            Some(e) => Some(Reply::TooBig(e.message.clone())),
            None => Some(Reply::Answer(answer)),
        }
    }

    fn stop(&mut self, why: String) -> Option<Reply> {
        self.got.stats.stopped = Some(why.clone());
        self.halt = Some(why);
        None
    }

    fn halt_with(&mut self, why: String) {
        self.got.stats.notes.push(format!("{why}: the rest waits for the next sync"));
        self.halt = Some(why);
    }

    fn halted(&self) -> String {
        self.halt.clone().unwrap_or_else(|| "not read".into())
    }

    fn miss_repo(&mut self, repo: usize, why: &str) {
        let name = &self.ask.repos[repo].repo;
        self.got.errors.push(format!("{name}: {why}"));
        self.mark_missed(repo, why);
    }

    fn miss_pr(&mut self, w: &Want, why: &str) {
        let name = &self.ask.repos[w.repo].repo;
        self.got.errors.push(format!("{name}#{}: {why}", w.number));
        self.mark_missed(w.repo, &format!("#{} not read", w.number));
    }

    fn mark_missed(&mut self, repo: usize, why: &str) {
        let got = self.got.repos.entry(self.ask.repos[repo].repo.clone()).or_default();
        got.missed.get_or_insert_with(|| why.to_string());
    }

    /// Every repo's open PRs to the end of the list, and its done PRs back to its `done_since`.
    fn list(&mut self) -> Vec<(usize, LightPr)> {
        let ask = self.ask;
        let mut lists: Vec<Listing> = ask
            .repos
            .iter()
            .map(|r| Listing {
                open: Some(Page::First),
                done: Some(Page::First),
                bases: r.bases.keys().filter(|b| client::safe_ref(b)).cloned().collect(),
            })
            .collect();
        let mut out = Vec::new();
        loop {
            let pending: Vec<usize> =
                (0..lists.len()).filter(|&i| lists[i].open.is_some() || lists[i].done.is_some()).collect();
            if pending.is_empty() {
                break;
            }
            let asks: Vec<ListAsk> = pending
                .iter()
                .map(|&i| ListAsk {
                    repo: &ask.repos[i].repo,
                    open: lists[i].open.as_ref(),
                    done: lists[i].done.as_ref(),
                    bases: &lists[i].bases,
                })
                .collect();
            let reply = match client::list_query(&asks) {
                Ok(q) => self.ask_github(&q, false),
                Err(e) => {
                    self.got.stats.stopped = Some(e.message.clone());
                    self.halt = Some(e.message);
                    None
                }
            };
            let answer = match reply {
                Some(Reply::Answer(a)) => a,
                Some(Reply::TooBig(why)) => {
                    for &i in &pending {
                        self.miss_repo(i, &why);
                    }
                    break;
                }
                None => {
                    let why = self.halted();
                    for &i in &pending {
                        self.mark_missed(i, &why);
                    }
                    break;
                }
            };
            for (k, &i) in pending.iter().enumerate() {
                match alias::<RepoList>(&answer, &format!("r{k}")) {
                    Ok(list) => {
                        if let Err(why) = self.read_list(i, &mut lists[i], list, &mut out) {
                            self.miss_repo(i, &why);
                            lists[i] = Listing { open: None, done: None, bases: Vec::new() };
                        }
                    }
                    Err(why) => {
                        self.miss_repo(i, &why);
                        lists[i] = Listing { open: None, done: None, bases: Vec::new() };
                    }
                }
            }
        }
        out
    }

    /// One answer's pages of a repo: its PRs, the next cursors, and its base tips (asked on the first call only).
    fn read_list(
        &mut self,
        i: usize,
        l: &mut Listing,
        list: RepoList,
        out: &mut Vec<(usize, LightPr)>,
    ) -> std::result::Result<(), String> {
        let ask = self.ask;
        let repo = &ask.repos[i];
        let got = self.got.repos.entry(repo.repo.clone()).or_default();
        for (k, base) in std::mem::take(&mut l.bases).into_iter().enumerate() {
            let tip = list.refs.get(&format!("b{k}")).and_then(|r| r.pointer("/target/oid")).and_then(|v| v.as_str());
            if let Some(tip) = tip {
                got.bases.insert(base, tip.to_string());
            }
        }
        if l.open.is_some() {
            let page = list.open.ok_or("GitHub returned no open PR list")?;
            out.extend(page.nodes.into_iter().flatten().map(|p| (i, p)));
            l.open = next(&page.page_info)?;
        }
        if l.done.is_some() {
            let page = list.done.ok_or("GitHub returned no closed PR list")?;
            let mut older = false;
            for p in page.nodes.into_iter().flatten() {
                if p.updated_at.is_some_and(|t| t < repo.done_since) {
                    older = true;
                } else {
                    out.push((i, p));
                }
            }
            l.done = if older { None } else { next(&page.page_info)? };
        }
        Ok(())
    }

    /// The listed PRs to read in full, most pressing first; the others stand as stored.
    fn choose(&mut self, listed: Vec<(usize, LightPr)>) -> Vec<Want> {
        let mut seen: BTreeMap<String, (usize, LightPr)> = BTreeMap::new();
        for (i, p) in listed {
            match seen.get(&p.url) {
                Some((_, q)) if q.updated_at >= p.updated_at => {}
                _ => {
                    seen.insert(p.url.clone(), (i, p));
                }
            }
        }
        self.got.stats.listed = seen.len() as u32;
        let ask = self.ask;
        let mut wants = Vec::new();
        for (url, (i, p)) in seen {
            let open = p.state == "OPEN";
            let why = match ask.known.get(&url) {
                None => Some(Why::Changed),
                Some(k) if changed(k, &p) => Some(Why::Changed),
                Some(k) if open && (k.settling || self.base_moved(i, k)) => Some(Why::Settling),
                Some(_) if open && ask.full => Some(Why::Refresh),
                Some(_) => None,
            };
            match why {
                Some(why) => wants.push(Want { repo: i, number: p.number, why }),
                None => self.got.unchanged.push(url),
            }
        }
        wants.sort_by_key(|w| (w.why, w.repo, w.number));
        wants
    }

    /// The stored PR's base branch has a new tip since its repo's last full read.
    fn base_moved(&self, repo: usize, k: &Known) -> bool {
        let Some(base) = &k.base else { return false };
        let was = self.ask.repos[repo].bases.get(base).cloned().flatten();
        let now = self.got.repos.get(&self.ask.repos[repo].repo).and_then(|g| g.bases.get(base));
        matches!((was, now), (Some(was), Some(now)) if was != *now)
    }

    /// Reads the wanted PRs in full, in batches of `DETAIL_NODES`. A batch GitHub refuses as too big is read again
    /// in halves; a PR it refuses even alone fails by itself.
    fn details(&mut self, wants: Vec<Want>) {
        let ask = self.ask;
        let size = (DETAIL_NODES / client::detail_nodes().max(1)).max(1) as usize;
        let mut queue: VecDeque<Vec<Want>> = wants.chunks(size).map(<[Want]>::to_vec).collect();
        let (mut open, mut done) = (Vec::new(), Vec::new());
        while let Some(batch) = queue.pop_front() {
            let prs: Vec<(&str, i64)> = batch.iter().map(|w| (ask.repos[w.repo].repo.as_str(), w.number)).collect();
            let reply = match client::detail_query(&prs) {
                Ok(q) => self.ask_github(&q, batch.len() > 1),
                Err(e) => {
                    batch.iter().for_each(|w| self.miss_pr(w, &e.message));
                    continue;
                }
            };
            let Some(reply) = reply else {
                let left: Vec<Want> = batch.into_iter().chain(queue.drain(..).flatten()).collect();
                let why = self.halted();
                // A full sync's refresh left unread misses no change: it does not hold the repo's watermark.
                for w in left.iter().filter(|w| w.why != Why::Refresh) {
                    self.mark_missed(w.repo, &why);
                }
                if self.got.stats.stopped.is_none() {
                    self.got.stats.notes.push(format!("{} PRs wait for the next sync to be read in full", left.len()));
                }
                break;
            };
            let answer = match reply {
                Reply::Answer(a) => a,
                Reply::TooBig(why) if batch.len() == 1 => {
                    self.miss_pr(&batch[0], &format!("GitHub refuses to read it in full even alone: {why}"));
                    continue;
                }
                Reply::TooBig(why) => {
                    self.got
                        .stats
                        .notes
                        .push(format!("GitHub refused {} PRs in one call ({why}); read again in halves", batch.len()));
                    let (a, b) = batch.split_at(batch.len() / 2);
                    queue.push_front(b.to_vec());
                    queue.push_front(a.to_vec());
                    continue;
                }
            };
            let mut alone = Vec::new();
            for (k, w) in batch.iter().enumerate() {
                let refused = answer.errors.iter().find(|e| e.too_big() && e.alias() == Some(format!("p{k}").as_str()));
                if let Some(e) = refused {
                    if batch.len() == 1 {
                        self.miss_pr(w, &format!("GitHub refuses to read it in full even alone: {}", e.message));
                    } else {
                        alone.push(w.clone());
                    }
                    continue;
                }
                match alias::<RepoNode>(&answer, &format!("p{k}")) {
                    Ok(RepoNode { name_with_owner, database_id, pull_request: Some(pr) }) => {
                        self.got.stats.detailed += 1;
                        let found = SearchPr { repository: RepoName { name_with_owner, database_id }, pr };
                        if found.pr.state == "OPEN" { open.push(Some(found)) } else { done.push(Some(found)) }
                    }
                    Ok(_) => self.miss_pr(w, "GitHub has no such PR"),
                    Err(why) => self.miss_pr(w, &why),
                }
            }
            if !alone.is_empty() {
                self.got.stats.notes.push(format!(
                    "GitHub refused {} PRs as over its resource limits in a call of {}; each is read again alone",
                    alone.len(),
                    batch.len()
                ));
                for w in alone.into_iter().rev() {
                    queue.push_front(vec![w]);
                }
            }
        }
        let data = Data { open: Some(Nodes { nodes: open }), done: Some(Nodes { nodes: done }), r0: None };
        self.got.resp = Response { data: Some(data), errors: Vec::new() };
    }
}

/// The list's next page, or none at its end.
fn next(info: &super::node::PageInfo) -> std::result::Result<Option<Page>, String> {
    match (info.has_next_page, &info.end_cursor) {
        (false, _) => Ok(None),
        (true, Some(c)) => Ok(Some(Page::After(c.clone()))),
        (true, None) => Err("GitHub named a next page without its cursor".into()),
    }
}

/// The stored PR differs from what the list shows.
fn changed(k: &Known, p: &LightPr) -> bool {
    let state = match (p.state.as_str(), p.is_draft) {
        ("OPEN", true) => PrState::Draft,
        ("OPEN", false) => PrState::Open,
        ("MERGED", _) => PrState::Merged,
        _ => PrState::Closed,
    };
    k.state != state || k.head != p.head_ref_oid || k.updated_at.is_none() || k.updated_at != p.updated_at
}

/// One alias's answer, or why it has none: its own error, the call's, or nothing at all.
fn alias<T: DeserializeOwned>(answer: &Aliased, name: &str) -> std::result::Result<T, String> {
    let own: Vec<&str> = answer.errors.iter().filter(|e| e.alias() == Some(name)).map(|e| e.message.as_str()).collect();
    if !own.is_empty() {
        return Err(own.join("; "));
    }
    match answer.data.as_ref().and_then(|d| d.get(name)).filter(|v| !v.is_null()) {
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| format!("GitHub's answer could not be read: {e}")),
        None => {
            let general: BTreeSet<&str> =
                answer.errors.iter().filter(|e| e.alias().is_none()).map(|e| e.message.as_str()).collect();
            Err(if general.is_empty() {
                "GitHub returned nothing for it".into()
            } else {
                general.into_iter().collect::<Vec<_>>().join("; ")
            })
        }
    }
}

#[cfg(test)]
mod tests;
