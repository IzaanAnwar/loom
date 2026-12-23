//! The whole sync's PR read, in two passes. A light list names every open PR of each repo and the PRs closed or
//! merged since that repo's last full read. Only PRs that changed, whose CI or mergeability is still settling, whose
//! base branch moved or that a wait watches are read again in full, in batches sized to GitHub's per-query limits;
//! a full sync also refreshes every open PR, the longest unread first. Each repo's outcome is its own, and so is each
//! PR's; a spent rate limit, a sign-in problem or a failed call stops the read and says so.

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
/// Nodes one detail call asks for at most: a few PRs, well inside the time GitHub gives one query.
pub const DETAIL_NODES: u32 = 2_600;
/// Single-PR calls GitHub times out on in a row before the read takes GitHub as failing and stops.
const TIMEOUTS_ALONE: u32 = 2;

/// One GraphQL call: the raw body, or why no answer came.
pub type Call<'a> = dyn FnMut(&str) -> std::result::Result<Vec<u8>, String> + 'a;

/// What the read asks for, planned from the stored rows.
#[derive(Clone, Debug, Default)]
pub struct Ask {
    pub repos: Vec<RepoAsk>,
    /// The stored PRs, by URL.
    pub known: BTreeMap<String, Known>,
    /// On a full sync (`sync.full_every`), every open PR last read in full before this is refreshed, the longest
    /// unread first; the refresh may take more than one sync.
    pub refresh_before: Option<Ts>,
    /// PRs an unsettled wait watches: read in full on every sync.
    pub watched: BTreeSet<String>,
    /// PRs GitHub could not read before, due to be tried again by number.
    pub retry: Vec<Retry>,
    /// PRs GitHub could not read before, not yet due.
    pub backoff: BTreeSet<String>,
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
    /// When it was last read in full.
    pub read_at: Option<Ts>,
}

/// A PR to read again by number.
#[derive(Clone, Debug)]
pub struct Retry {
    pub url: String,
    /// `owner/name`, as configured.
    pub repo: String,
    pub number: i64,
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
    /// PRs GitHub could not read in full this time; each is tried again by number later.
    pub unread: Vec<Unread>,
    /// No open PR due a refresh was left unread.
    pub refreshed: bool,
}

impl From<Response> for Got {
    fn from(resp: Response) -> Got {
        Got { resp, refreshed: true, ..Default::default() }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RepoGot {
    /// Why the repo was not read in full; none when it was.
    pub missed: Option<String>,
    /// Its base branches' tips, as read now.
    pub bases: BTreeMap<String, String>,
}

/// A PR GitHub could not read in full.
#[derive(Clone, Debug, PartialEq)]
pub struct Unread {
    pub url: String,
    pub repo: String,
    pub number: i64,
    pub error: String,
}

/// Lists every repo, then reads in full the PRs that need it.
pub fn read(ask: &Ask, call: &mut Call) -> Got {
    let mut r = Reader { ask, call, got: Got { refreshed: true, ..Default::default() }, halt: None, timeouts: 0 };
    for repo in &ask.repos {
        r.got.repos.insert(repo.repo.clone(), RepoGot::default());
    }
    let listed = r.list();
    let mut wants = r.choose(listed);
    r.add_retries(&mut wants);
    r.details(wants);
    r.got
}

struct Reader<'a, 'c> {
    ask: &'a Ask,
    call: &'a mut Call<'c>,
    got: Got,
    /// Why no further call is made this sync.
    halt: Option<String>,
    /// Single-PR calls GitHub timed out on in a row.
    timeouts: u32,
}

/// A repo's list, while it reads.
struct Listing {
    open: Option<Page>,
    done: Option<Page>,
    bases: Vec<String>,
}

impl Listing {
    fn pending(&self) -> bool {
        self.open.is_some() || self.done.is_some()
    }

    fn ended() -> Listing {
        Listing { open: None, done: None, bases: Vec::new() }
    }
}

/// A call's answer, or GitHub refusing the whole call as too big or too slow.
enum Reply {
    Answer(Aliased),
    TooBig(String),
}

/// GitHub gave up on a slow query: a gateway error from the API or from `gh` (`cmd::graphql_answer`), or its
/// GraphQL timeout message.
fn timed_out(e: &str) -> bool {
    e.contains("HTTP 502") || e.contains("HTTP 504") || e.contains(super::cmd::GAVE_UP) || e.contains(TIMEOUT_MESSAGE)
}

/// What GitHub's GraphQL says when a query ran out of time.
pub const TIMEOUT_MESSAGE: &str = "may be the result of a timeout";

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
    url: String,
    why: Why,
    /// Its last full read, oldest first within a reason.
    read_at: Option<Ts>,
}

impl Reader<'_, '_> {
    /// One call, unless the read halted. A spent rate limit, a sign-in problem, a failed call or an answer that is
    /// not GraphQL stops the read; a rate limit running low halts it. For a detail call, GitHub timing out is a
    /// refusal as too big rather than a stop.
    fn ask_github(&mut self, query: &str, detail: bool) -> Option<Reply> {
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
            Err(e) if detail && timed_out(&e) => return Some(Reply::TooBig(e)),
            Err(e) => return self.stop(e),
        };
        let answer = self.parse(&body)?;
        match answer.errors.iter().find(|e| (e.too_big() || e.too_slow()) && e.alias().is_none()) {
            Some(e) => Some(Reply::TooBig(e.message.clone())),
            None => Some(Reply::Answer(answer)),
        }
    }

    /// A GraphQL body, its rate limit counted; a body that isn't one, or a spent rate limit, stops the read.
    fn parse(&mut self, body: &[u8]) -> Option<Aliased> {
        let answer = match serde_json::from_slice::<Aliased>(body) {
            Ok(a) if a.data.is_some() || !a.errors.is_empty() => a,
            _ => {
                let text: String = String::from_utf8_lossy(body).chars().take(200).collect();
                self.stop(format!("gh api graphql: not a GraphQL answer: {text}"));
                return None;
            }
        };
        if let Some(e) = answer.errors.iter().find(|e| e.rate_limited()) {
            self.stop(format!("GitHub's rate limit is spent: {}", e.message));
            return None;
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
        Some(answer)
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

    fn mark_missed(&mut self, repo: usize, why: &str) {
        let got = self.got.repos.entry(self.ask.repos[repo].repo.clone()).or_default();
        got.missed.get_or_insert_with(|| why.to_string());
    }

    /// A PR GitHub could not read in full: an error of its own, tried again by number later. Its repo still counts
    /// as read.
    fn unread(&mut self, w: &Want, why: &str) {
        let repo = self.ask.repos[w.repo].repo.clone();
        self.got.errors.push(format!("{repo}#{}: {why}", w.number));
        self.got.unread.push(Unread { url: w.url.clone(), repo, number: w.number, error: why.to_string() });
    }

    /// Every repo's open PRs to the end of the list, and its done PRs back to its `done_since`.
    fn list(&mut self) -> Vec<(usize, LightPr)> {
        let mut lists: Vec<Listing> = self
            .ask
            .repos
            .iter()
            .map(|r| Listing {
                open: Some(Page::First),
                done: Some(Page::First),
                bases: r.bases.keys().filter(|b| client::safe_ref(b)).cloned().collect(),
            })
            .collect();
        let mut out = Vec::new();
        while self.list_round(&mut lists, &mut out) {}
        out
    }

    /// One list call for every repo with pages left; false once none has, or the read halted.
    fn list_round(&mut self, lists: &mut [Listing], out: &mut Vec<(usize, LightPr)>) -> bool {
        let ask = self.ask;
        let pending: Vec<usize> = (0..lists.len()).filter(|&i| lists[i].pending()).collect();
        if pending.is_empty() {
            return false;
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
            Err(e) => self.stop(e.message),
        };
        let answer = match reply {
            Some(Reply::Answer(a)) => a,
            Some(Reply::TooBig(why)) => {
                pending.iter().for_each(|&i| self.miss_repo(i, &why));
                return false;
            }
            None => {
                let why = self.halted();
                pending.iter().for_each(|&i| self.mark_missed(i, &why));
                return false;
            }
        };
        for (k, &i) in pending.iter().enumerate() {
            let read =
                alias::<RepoList>(&answer, &format!("r{k}")).and_then(|l| self.read_list(i, &mut lists[i], l, out));
            if let Err(why) = read {
                self.miss_repo(i, &why);
                lists[i] = Listing::ended();
            }
        }
        true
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

    /// The listed PRs to read in full, most pressing first and the longest unread first within each reason; the
    /// others stand as stored.
    fn choose(&mut self, listed: Vec<(usize, LightPr)>) -> Vec<Want> {
        let seen = newest_by_url(listed);
        self.got.stats.listed = seen.len() as u32;
        let mut wants = Vec::new();
        let mut waiting = 0;
        for (url, (i, p)) in seen {
            if self.ask.backoff.contains(&url) {
                waiting += 1;
                continue;
            }
            let read_at = self.ask.known.get(&url).and_then(|k| k.read_at);
            match self.why(&url, i, &p) {
                Some(why) => wants.push(Want { repo: i, number: p.number, url, why, read_at }),
                None => self.got.unchanged.push(url),
            }
        }
        if waiting > 0 {
            self.got.stats.notes.push(format!("{waiting} PRs GitHub could not read wait to be tried again"));
        }
        wants.sort_by_key(|w| (w.why, w.read_at, w.repo, w.number));
        wants
    }

    /// Why a listed PR is read in full, if it is.
    fn why(&self, url: &str, repo: usize, p: &LightPr) -> Option<Why> {
        let open = p.state == "OPEN";
        match self.ask.known.get(url) {
            None => Some(Why::Changed),
            Some(k) if changed(k, p) => Some(Why::Changed),
            Some(k) if k.settling && open || self.ask.watched.contains(url) || open && self.base_moved(repo, k) => {
                Some(Why::Settling)
            }
            Some(k) if open && self.ask.refresh_before.is_some_and(|t| k.read_at.is_none_or(|r| r < t)) => {
                Some(Why::Refresh)
            }
            Some(_) => None,
        }
    }

    /// The PRs due to be tried again, unless the list already wants them.
    fn add_retries(&self, wants: &mut Vec<Want>) {
        for r in &self.ask.retry {
            let Some(repo) = self.ask.repos.iter().position(|a| a.repo.eq_ignore_ascii_case(&r.repo)) else { continue };
            if !wants.iter().any(|w| w.url == r.url) {
                let want = Want { repo, number: r.number, url: r.url.clone(), why: Why::Changed, read_at: None };
                let at = wants.iter().position(|w| w.why > Why::Changed).unwrap_or(wants.len());
                wants.insert(at, want);
            }
        }
    }

    /// The stored PR's base branch has a new tip since its repo's last full read.
    fn base_moved(&self, repo: usize, k: &Known) -> bool {
        let Some(base) = &k.base else { return false };
        let was = self.ask.repos[repo].bases.get(base).cloned().flatten();
        let now = self.got.repos.get(&self.ask.repos[repo].repo).and_then(|g| g.bases.get(base));
        matches!((was, now), (Some(was), Some(now)) if was != *now)
    }

    /// Reads the wanted PRs in full, in batches of `DETAIL_NODES`. A batch GitHub refuses as too big or too slow is
    /// read again in halves; a PR it refuses even alone fails by itself.
    fn details(&mut self, wants: Vec<Want>) {
        let size = (DETAIL_NODES / client::detail_nodes().max(1)).max(1) as usize;
        let mut queue: VecDeque<Vec<Want>> = wants.chunks(size).map(<[Want]>::to_vec).collect();
        let mut read = Vec::new();
        while let Some(batch) = queue.pop_front() {
            match self.ask_batch(&batch) {
                Some(Reply::Answer(answer)) => {
                    self.timeouts = 0;
                    let alone = self.take_batch(&batch, &answer, &mut read);
                    for w in alone.into_iter().rev() {
                        queue.push_front(vec![w]);
                    }
                }
                Some(Reply::TooBig(why)) => self.split(batch, &why, &mut queue),
                None => {
                    self.halt_remaining(batch.into_iter().chain(queue.drain(..).flatten()).collect());
                    break;
                }
            }
        }
        let (open, done): (Vec<_>, Vec<_>) = read.into_iter().partition(|p: &SearchPr| p.pr.state == "OPEN");
        let nodes = |v: Vec<SearchPr>| Some(Nodes { nodes: v.into_iter().map(Some).collect() });
        let data = Data { open: nodes(open), done: nodes(done), r0: None };
        self.got.resp = Response { data: Some(data), errors: Vec::new() };
    }

    fn ask_batch(&mut self, batch: &[Want]) -> Option<Reply> {
        let ask = self.ask;
        let prs: Vec<(&str, i64)> = batch.iter().map(|w| (ask.repos[w.repo].repo.as_str(), w.number)).collect();
        match client::detail_query(&prs) {
            Ok(q) => self.ask_github(&q, true),
            Err(e) => self.stop(e.message),
        }
    }

    /// A call GitHub refused as too big or too slow: two halves go back on the queue, and a single PR fails by
    /// itself. Single PRs timing out `TIMEOUTS_ALONE` times in a row stop the read.
    fn split(&mut self, batch: Vec<Want>, why: &str, queue: &mut VecDeque<Vec<Want>>) {
        if let [w] = batch.as_slice() {
            self.unread(w, &format!("GitHub refuses to read it in full even alone: {why}"));
            if timed_out(why) {
                self.timeouts += 1;
                if self.timeouts >= TIMEOUTS_ALONE {
                    self.stop(format!("GitHub keeps timing out, even on one PR: {why}"));
                }
            }
            return;
        }
        let n = batch.len();
        self.got.stats.notes.push(format!("GitHub refused {n} PRs in one call ({why}); read again in halves"));
        let (a, b) = batch.split_at(n / 2);
        queue.push_front(b.to_vec());
        queue.push_front(a.to_vec());
    }

    /// One detail answer: each PR read, or its error. Returns the PRs GitHub refused within a bigger call, to read
    /// again alone.
    fn take_batch(&mut self, batch: &[Want], answer: &Aliased, read: &mut Vec<SearchPr>) -> Vec<Want> {
        let mut alone = Vec::new();
        for (k, w) in batch.iter().enumerate() {
            let name = format!("p{k}");
            let refused =
                answer.errors.iter().find(|e| (e.too_big() || e.too_slow()) && e.alias() == Some(name.as_str()));
            if let Some(e) = refused {
                match batch.len() {
                    1 => self.unread(w, &format!("GitHub refuses to read it in full even alone: {}", e.message)),
                    _ => alone.push(w.clone()),
                }
                continue;
            }
            match alias::<RepoNode>(answer, &name) {
                Ok(RepoNode { name_with_owner, database_id, pull_request: Some(pr) }) => {
                    self.got.stats.detailed += 1;
                    read.push(SearchPr { repository: RepoName { name_with_owner, database_id }, pr });
                }
                Ok(_) => self.unread(w, "GitHub has no such PR"),
                Err(why) => self.unread(w, &why),
            }
        }
        if !alone.is_empty() {
            self.got.stats.notes.push(format!(
                "GitHub refused {} PRs as over its resource limits in a call of {}; each is read again alone",
                alone.len(),
                batch.len()
            ));
        }
        alone
    }

    /// The read halted with `left` unread. A change left unread holds its repo's watermark; a full sync's refresh
    /// left unread does not, but the refresh is not complete.
    fn halt_remaining(&mut self, left: Vec<Want>) {
        let why = self.halted();
        for w in &left {
            match w.why {
                Why::Refresh => self.got.refreshed = false,
                _ => self.mark_missed(w.repo, &why),
            }
        }
        if self.got.stats.stopped.is_none() {
            self.got.stats.notes.push(format!("{} PRs wait for the next sync to be read in full", left.len()));
        }
    }
}

/// Each listed PR once: a PR on two lists (closed while the read paged) is taken as last updated.
fn newest_by_url(listed: Vec<(usize, LightPr)>) -> BTreeMap<String, (usize, LightPr)> {
    let mut seen: BTreeMap<String, (usize, LightPr)> = BTreeMap::new();
    for (i, p) in listed {
        if seen.get(&p.url).is_none_or(|(_, q)| q.updated_at < p.updated_at) {
            seen.insert(p.url.clone(), (i, p));
        }
    }
    seen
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
