//! Live session cards (v3): who each session is, what it is on, what it is doing in plain words, what it waits on,
//! when it should be done and what it has spent. One read for `loom status --table`, Home and the Room's presence,
//! so nobody has to ask "status?".

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::item_key::ItemKeys;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{EventQuery, Reader, RunQuery};

use super::Ctx;
use super::room::{self, RoomMember};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Card {
    pub handle: String,
    pub session_id: String,
    /// working, idle, waiting (on the owner), resting, quiet (no sign of life).
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<WorkRef>,
    /// What it does now ("running the tests"), or did last ("ran the tests, 12 min ago") when not working.
    pub doing: String,
    /// `doing` without its age ("ran the tests"), for a reader that writes the age itself.
    #[serde(skip)]
    pub bare: String,
    /// When that action began.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_at: Option<Ts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_on: Option<String>,
    /// When its current work should be done ("~10 min"), from measured run times.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eta: Option<String>,
    pub subagents: u32,
    /// Its live subagents, each with its own item.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub subs: Vec<SubCard>,
    /// Tokens its runs used in the last 24 h, cache included.
    pub tokens_today: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weekly_pct: Option<f64>,
    pub last_seen_at: Ts,
}

/// A shell command, or a loom event kind, as a person says it.
pub fn plain(action: &str) -> String {
    // Every line up to a heredoc: a heredoc's body and a quoted string are text, not steps (a
    // commit message's "; the room" read as "ran the"), but a first line that only sets up (`cd x; export A=1`)
    // is not the step either ("running cd").
    let line = without_quotes(action.split("<<").next().unwrap_or(action));
    let action = line.as_str();
    // A compound command reads as its last real step: `cd x && cargo test` is running the tests.
    let steps: Vec<&str> =
        action.split("&&").flat_map(|p| p.split(['\n', ';', '|'])).map(|p| without_assignments(p.trim())).collect();
    let skip = [
        "cd", "export", "source", "set", "true", "echo", "unset", "pushd", "popd", "tee", "head", "tail", "grep", "jq",
    ];
    let main = steps.iter().rev().find(|p| p.split_whitespace().next().is_some_and(|w| !skip.contains(&w))).copied();
    // Every step a skip word (`cd x && grep y`): the last one that isn't `cd`/`export` says it.
    let Some(a) = main.or_else(|| {
        steps
            .iter()
            .rev()
            .find(|p| {
                p.split_whitespace()
                    .next()
                    .is_some_and(|w| !["cd", "export", "source", "set", "pushd", "popd", "true", "unset"].contains(&w))
            })
            .copied()
    }) else {
        return if action.trim().is_empty() { "starting".into() } else { "setting up the shell".into() };
    };
    let first = a.split_whitespace().next().unwrap_or("");
    let has = |w: &str| a.split_whitespace().any(|x| x == w);
    let file = |a: &str| a.rsplit(['/', ' ']).next().unwrap_or(a).to_string();
    if let Some(rest) = a.strip_prefix("loom lock run heavy -- ") {
        return plain(rest);
    }
    match first {
        "cargo" if has("test") || has("nextest") => "running the Rust tests".into(),
        "cargo" if has("clippy") => "linting (clippy)".into(),
        "cargo" if has("build") || has("check") => "building".into(),
        "go" if has("test") => "running the Go tests".into(),
        "go" if has("build") || has("vet") => "building".into(),
        "mvn" | "mvnw" | "./mvnw" => "running the Maven build".into(),
        "pnpm" | "npm" | "yarn" | "npx" if has("test") || a.contains("playwright") => "running the web tests".into(),
        "pnpm" | "npm" | "yarn" if has("build") => "building the web app".into(),
        "pnpm" | "npm" | "yarn" if has("install") || has("i") => "installing packages".into(),
        "pnpm" | "npm" | "yarn" if has("lint") || has("check") => "checking the web code".into(),
        "git" if has("commit") => "committing".into(),
        "git" if has("push") => "pushing".into(),
        "git" if has("rebase") || has("merge") => "merging branches".into(),
        "git" if has("worktree") => "setting up a worktree".into(),
        "git" => "reading git history".into(),
        "gh" if has("pr") && has("create") => "opening a PR".into(),
        "gh" if has("run") => "watching CI".into(),
        "gh" => "reading GitHub".into(),
        "kubectl" => "reading the cluster".into(),
        "terraform" => "planning infrastructure".into(),
        "curl" | "wget" => "calling a web service".into(),
        "sleep" => "waiting".into(),
        "loom" if has("room") => "talking in the room".into(),
        "loom" if has("evidence") => "recording evidence".into(),
        "loom" => "updating loom".into(),
        "cat" | "sed" | "head" | "tail" | "less" | "rg" | "grep" | "ls" | "find" | "wc" => "reading code".into(),
        "file.changed" => format!("editing {}", file(a)),
        "git.commit" => "committing".into(),
        "git.push" => "pushing".into(),
        "test.ran" => "running tests".into(),
        "skill.invoked" => "following a skill".into(),
        "pr.linked" => "opening a PR".into(),
        "evidence.added" => "recording evidence".into(),
        "decision.asked" => "asking you".into(),
        "worktree.added" => "setting up a worktree".into(),
        "" => "starting".into(),
        "make" => "running make".into(),
        "du" | "df" => "checking disk space".into(),
        "python" | "python3" | "node" | "bash" | "sh" | "zsh" => "running a script".into(),
        "sqlite3" => "reading the database".into(),
        "docker" => "working with containers".into(),
        "claude" => "running Claude Code".into(),
        _ if first.contains('.') && !first.contains('/') => "working".into(),
        "for" | "while" | "until" | "if" | "do" | "done" | "then" | "fi" | "else" | "case" | "esac" => {
            "running a script".into()
        }
        // "running a command" said nothing; the program's name does.
        _ => match first
            .rsplit('/')
            .next()
            .and_then(|p| p.split('.').next())
            .filter(|p| p.len() >= 2 && p.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c)))
        {
            Some(p) => format!("running {p}"),
            None => "running a command".into(),
        },
    }
}

/// A step without its leading `NAME=value` words: `A=1 cargo test` runs cargo, and `n=3` alone runs nothing.
fn without_assignments(step: &str) -> &str {
    let mut rest = step;
    while let Some(word) = rest.split_whitespace().next()
        && word
            .split_once('=')
            .is_some_and(|(name, _)| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
    {
        rest = rest[word.len()..].trim_start();
    }
    rest
}

/// `s` with what its single and double quotes enclose taken out (an unclosed quote runs to the end).
fn without_quotes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut quote: Option<char> = None;
    for c in s.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '\'' || c == '"' => quote = Some(c),
            None => out.push(c),
        }
    }
    out
}

/// The past tense of `plain`, for a session that isn't working now.
fn past(doing: &str) -> String {
    let swaps = [
        ("running", "ran"),
        ("building", "built"),
        ("linting", "linted"),
        ("committing", "committed"),
        ("pushing", "pushed"),
        ("merging", "merged"),
        ("setting up", "set up"),
        ("reading", "read"),
        ("opening", "opened"),
        ("watching", "watched"),
        ("planning", "planned"),
        ("calling", "called"),
        ("talking", "talked"),
        ("recording", "recorded"),
        ("updating", "updated"),
        ("editing", "edited"),
        ("installing", "installed"),
        ("checking", "checked"),
        ("following", "followed"),
        ("asking", "asked"),
        ("waiting", "waited"),
        ("working", "worked"),
        ("starting", "started"),
    ];
    for (now, then) in swaps {
        if let Some(rest) = doing.strip_prefix(now) {
            return format!("{then}{rest}");
        }
    }
    doing.to_string()
}

pub fn ago(now: Ts, t: Ts) -> String {
    let m = now.secs_since(t) / 60;
    match m {
        0 => "just now".into(),
        1..=59 => format!("{m} min ago"),
        60..=2879 => format!("{} h ago", m / 60),
        _ => format!("{} d ago", m / 1440),
    }
}

fn mins(secs: u64) -> String {
    match secs / 60 {
        0 => "under a minute".into(),
        m @ 1..=119 => format!("~{m} min"),
        m => format!("~{} h", m / 60),
    }
}

/// The runtime setting with how far back a session's own facts count for its card.
pub const FRESH_KEY: &str = "cards.fresh_for";
const SIGN_KINDS: &[&str] = &[
    ty::TOOL_BASH,
    ty::FILE_CHANGED,
    ty::TEST_RAN,
    ty::GIT_COMMIT,
    ty::GIT_PUSH,
    ty::WORKTREE_ADDED,
    ty::PR_LINKED,
    ty::PR_OPENED,
    ty::MSG_SENT,
    ty::EVIDENCE_ADDED,
    ty::DECISION_ASKED,
];
const SIGNS_READ: usize = 400;
/// What a card's Doing reads: the calls a member made, not loom's bookkeeping.
const ACTION_KINDS: &[&str] = &[ty::TOOL_BASH, ty::FILE_CHANGED, ty::GIT_COMMIT, ty::GIT_PUSH, ty::WORKTREE_ADDED];

/// Why a card names an item, strongest first: a live subagent's `Work:` line, the worktree or branch its
/// commands ran in, a PR it touched, then the items its messages, evidence and questions name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    Subagent,
    Worktree,
    Pr,
    Said,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sign {
    pub at: Ts,
    pub basis: Basis,
    pub item: String,
}

/// A live subagent under its session's card.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SubCard {
    pub handle: String,
    pub kind: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<WorkRef>,
    pub doing: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_at: Option<Ts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_on: Option<String>,
}

/// What one event says a session works on.
pub fn signs(
    e: &Event,
    keys: &ItemKeys,
    pr_items: &mut dyn FnMut(&str) -> Vec<String>,
    repo_of: &dyn Fn(&str) -> Option<String>,
) -> Vec<Sign> {
    let mut out = Vec::new();
    let mut add = |basis: Basis, item: String| {
        if !out.iter().any(|s: &Sign| s.item == item && s.basis <= basis) {
            out.push(Sign { at: e.ts, basis, item });
        }
    };
    let text = |k: &str| e.data.get(k).and_then(Value::as_str);
    match e.kind.as_str() {
        ty::TOOL_BASH => {
            // Quoted text is what a command says (a room message, a commit message), not where it runs.
            let cmd = &unquoted(e.subject.as_deref().unwrap_or(""));
            for w in text("dir").into_iter().flat_map(|d| branch_items(d, keys)).chain(branch_items(cmd, keys)) {
                add(Basis::Worktree, w);
            }
            for url in pr_refs(cmd, text("dir").and_then(repo_of).as_deref()) {
                for w in pr_items(&url) {
                    add(Basis::Pr, w);
                }
            }
            if let [one] = named_items(cmd, keys).as_slice() {
                add(Basis::Said, one.clone());
            }
        }
        ty::FILE_CHANGED | ty::TEST_RAN => {
            for w in branch_items(e.subject.as_deref().unwrap_or(""), keys) {
                add(Basis::Worktree, w);
            }
        }
        ty::GIT_COMMIT | ty::GIT_PUSH | ty::WORKTREE_ADDED => {
            let branch = text("branch").or(e.subject.as_deref()).unwrap_or("");
            for w in e
                .work_id
                .clone()
                .into_iter()
                .chain(branch_items(branch, keys))
                .chain(text("dir").into_iter().flat_map(|d| branch_items(d, keys)))
            {
                add(Basis::Worktree, w);
            }
        }
        ty::PR_LINKED | ty::PR_OPENED => {
            if let Some(w) = e.work_id.clone() {
                add(Basis::Pr, w);
            }
        }
        _ => {
            // A message listing several items names none of them as the one in hand.
            let named = text("text").map(|t| named_items(t, keys)).unwrap_or_default();
            let one = if let [one] = named.as_slice() { Some(one.clone()) } else { None };
            if let Some(w) = e.work_id.clone().or(one) {
                add(Basis::Said, w);
            }
        }
    }
    out
}

/// The item a session works on now: the newest worktree, branch or PR it touched in the last half of `window`,
/// else the newest item it named then, else the same over the whole `window`. A live subagent's item comes before
/// any of these (the caller's). The halves keep a switch to new work from showing the old item for long.
pub fn current(signs: &[Sign], anchor: Ts, window: std::time::Duration) -> Option<&Sign> {
    let pick = |w: std::time::Duration, said: bool| {
        let from = anchor.minus(w);
        signs
            .iter()
            .filter(|s| s.at >= from && s.at <= anchor && (s.basis == Basis::Said) == said)
            .min_by(|a, b| b.at.cmp(&a.at))
    };
    let half = window / 2;
    pick(half, false).or_else(|| pick(half, true)).or_else(|| pick(window, false)).or_else(|| pick(window, true))
}

/// `text` without its quoted parts and anything after a heredoc marker.
fn unquoted(text: &str) -> String {
    let text = text.split("<<").next().unwrap_or(text);
    let mut out = String::with_capacity(text.len());
    let mut quote: Option<char> = None;
    for c in text.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                out.push(' ');
            }
            None => out.push(c),
        }
    }
    out
}

/// `item-12-x` path segments and branch names (`item-12` alone is a branch only in a ref or a path).
fn branch_items(text: &str, keys: &ItemKeys) -> Vec<String> {
    let mut out = Vec::new();
    for seg in text.split(|c: char| {
        c.is_whitespace() || matches!(c, '/' | ':' | '=' | '"' | '\'' | '`' | '(' | ')' | ';' | '&' | '|')
    }) {
        let slug = keys.id_at(seg).filter(|(_, len)| seg[*len..].starts_with('-') && seg.len() > len + 1);
        if let Some((w, _)) = slug
            && !out.contains(&w)
        {
            out.push(w);
        }
    }
    out
}

/// `ITEM-12` written as an id (its key's spelling), as loom commands and messages name items.
fn named_items(text: &str, keys: &ItemKeys) -> Vec<String> {
    keys.find(text).into_iter().filter(|id| text.contains(id.as_str())).collect()
}

/// PR URLs a command names: a PR URL, or `gh pr <verb> N` with `-R`/`--repo owner/name` or in a clone of `repo`.
fn pr_refs(cmd: &str, repo: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    for w in cmd.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '(' | ')')) {
        if let Some(i) = w.find("github.com/") {
            let parts: Vec<&str> = w[i + 11..].split('/').collect();
            if parts.len() >= 4
                && parts[2] == "pull"
                && let Ok(n) = parts[3].trim_end_matches(|c: char| !c.is_ascii_digit()).parse::<u64>()
            {
                out.push(format!("https://github.com/{}/{}/pull/{n}", parts[0], parts[1]));
            }
        }
    }
    if let Some((n, r)) = gh_pr(cmd)
        && let Some(full) = r.or(repo)
    {
        out.push(format!("https://github.com/{full}/pull/{n}"));
    }
    out.dedup();
    out
}

/// `gh pr <verb> N [-R owner/name]`: the number and the repo it names.
fn gh_pr(cmd: &str) -> Option<(u64, Option<&str>)> {
    let words: Vec<&str> = cmd.split_whitespace().collect();
    let at = words.windows(2).position(|p| p[0] == "gh" && p[1] == "pr")?;
    let rest = &words[at + 2..];
    let n = rest.iter().skip(1).take(4).find_map(|w| w.trim_start_matches('#').parse::<u64>().ok())?;
    let repo = rest.windows(2).find(|p| p[0] == "-R" || p[0] == "--repo").map(|p| p[1]).filter(|r| r.contains('/'));
    Some((n, repo))
}

/// `plain`, said with the repo, the PR and the item: "running the domains tests for ITEM-271", "reviewing #888".
pub fn describe(command: &str, key: Option<&str>, item: Option<&str>) -> String {
    let pr = gh_pr(command).map(|(n, _)| n);
    let verb = command.split_whitespace().skip_while(|w| *w != "pr").nth(1).unwrap_or("");
    let mut words = match (pr, verb) {
        (Some(n), "checks") => format!("waiting on CI for #{n}"),
        (Some(n), "merge") => format!("merging #{n}"),
        (Some(n), "view" | "diff" | "review" | "checkout") => format!("reviewing #{n}"),
        (Some(n), "comment") => format!("commenting on #{n}"),
        _ => {
            let w = plain(command);
            match key {
                Some(k) if w.starts_with("running the ") && w.ends_with(" tests") => format!("running the {k} tests"),
                Some(k) if w == "building" => format!("building {k}"),
                _ => w,
            }
        }
    };
    if let Some(item) = item
        && !words.contains('#')
        && !words.contains(item)
        && !matches!(words.as_str(), "talking in the room" | "updating loom" | "waiting" | "starting")
    {
        words.push_str(&format!(" for {item}"));
    }
    words
}

/// Every live session as a card, the orchestrator first.
pub fn cards(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Card>> {
    cards_of(r, ctx, &room::who(r, ctx, false)?)
}

/// `cards` for a room already read.
pub fn cards_of(r: &dyn Reader, ctx: &Ctx, room: &room::Room) -> Result<Vec<Card>> {
    let typical = super::queue::typical(r, ctx.now)?;
    let weekly = r.latest_usage("seven_day")?.map(|u| u.pct);
    let window = super::settings::duration(r, ctx.cfg, FRESH_KEY)?;
    let keys = ItemKeys::load(ctx.cfg, r)?;
    let mut pr_cache: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let repo_cache: std::cell::RefCell<BTreeMap<String, Option<String>>> = Default::default();
    let mut work_cache: BTreeMap<String, Option<WorkRef>> = BTreeMap::new();
    let mut work_ref = |id: &str| -> Result<Option<WorkRef>> {
        if let Some(w) = work_cache.get(id) {
            return Ok(w.clone());
        }
        let w = r.work(id)?.as_ref().map(WorkRef::from);
        work_cache.insert(id.to_string(), w.clone());
        Ok(w)
    };
    let mut out = Vec::new();
    for m in room.members.iter().filter(|m| m.agent_id.is_none()) {
        let subs: Vec<&RoomMember> =
            room.members.iter().filter(|s| s.agent_id.is_some() && s.session_id == m.session_id).collect();
        let session = r.session(&m.session_id)?;
        let events = r.events(&EventQuery {
            session_id: Some(m.session_id.clone()),
            kinds: SIGN_KINDS.iter().map(|k| k.to_string()).collect(),
            since: Some(m.last_seen_at.minus(window)),
            newest_first: true,
            limit: Some(SIGNS_READ),
            ..Default::default()
        })?;
        let repo_of = |dir: &str| -> Option<String> {
            if let Some(k) = repo_cache.borrow().get(dir) {
                return k.clone();
            }
            let key = ctx.cfg.gh.repo_for_path(dir).and_then(|n| ctx.cfg.gh.resolve(&n).map(|(k, _)| k));
            repo_cache.borrow_mut().insert(dir.to_string(), key.clone());
            key
        };
        let repo_name = |dir: &str| -> Option<String> {
            repo_of(dir).and_then(|k| ctx.cfg.gh.repo_full(&ctx.cfg.gh.repos[&k]).ok())
        };
        let mut pr_items = |url: &str| -> Vec<String> {
            if let Some(v) = pr_cache.get(url) {
                return v.clone();
            }
            let v: Vec<String> = r
                .pr(url)
                .ok()
                .flatten()
                .map(|p| p.work_id.into_iter().chain(p.also_work).collect())
                .unwrap_or_default();
            pr_cache.insert(url.to_string(), v.clone());
            v
        };
        let mut all_signs = Vec::new();
        for e in &events {
            all_signs.extend(signs(e, &keys, &mut pr_items, &repo_name));
        }
        let live_sub = subs
            .iter()
            .filter(|s| s.status == "busy" && !s.work.is_empty())
            .max_by_key(|s| s.since)
            .and_then(|s| s.work.first().cloned());
        let session_run_item = session_run_item(r, m)?;
        let derived = current(&all_signs, m.last_seen_at, window).map(|s| s.item.clone());
        let item_id = live_sub.or(derived).or(session_run_item);
        let item = match &item_id {
            Some(id) => work_ref(id)?,
            None => None,
        };

        let own_run = m.run_id.as_deref();
        let action = events.iter().find(|e| {
            ACTION_KINDS.contains(&e.kind.as_str()) && (e.run_id.is_none() || e.run_id.as_deref() == own_run)
        });
        let action_text = |e: &Event| -> (String, Option<String>) {
            let subject = e.subject.clone().unwrap_or_default();
            let cmd = if e.kind == ty::TOOL_BASH { subject } else { format!("{} {subject}", e.kind) };
            (cmd, e.data.get("dir").and_then(Value::as_str).and_then(repo_of))
        };
        let busy = m.status == "busy" || subs.iter().any(|s| s.status == "busy");
        let owner_wait =
            m.waiting_on.iter().chain(subs.iter().flat_map(|s| s.waiting_on.iter())).find(|w| w.contains("(owner)"));
        let status = if session.as_ref().is_some_and(|s| s.rest_since.is_some()) {
            "resting"
        } else if m.status == "quiet" {
            "quiet"
        } else if owner_wait.is_some() {
            "waiting"
        } else if busy {
            "working"
        } else {
            "idle"
        };
        let action_at = m.running.as_ref().map(|x| x.since).or(action.map(|e| e.ts));
        let (source, key) = match (&m.running, action) {
            (Some(x), _) => (x.command.clone(), action.and_then(|e| action_text(e).1)),
            (None, Some(e)) => action_text(e),
            (None, None) => (String::new(), None),
        };
        let words = queued(m, describe(&source, key.as_deref(), item_id.as_deref()));
        let sub_cards: Vec<SubCard> = subs
            .iter()
            .map(|s| {
                let ev = events.iter().find(|e| ACTION_KINDS.contains(&e.kind.as_str()) && e.run_id == s.run_id);
                let action_at = s.running.as_ref().map(|x| x.since).or(ev.map(|e| e.ts));
                let (cmd, key) = match (&s.running, ev) {
                    (Some(x), _) => (x.command.clone(), ev.and_then(|e| action_text(e).1)),
                    (None, Some(e)) => action_text(e),
                    (None, None) => (String::new(), None),
                };
                let item = s.work.first().cloned();
                let words = queued(s, describe(&cmd, key.as_deref(), item.as_deref()));
                let busy = s.status == "busy";
                Ok(SubCard {
                    handle: s.handle.clone(),
                    kind: s.kind.clone(),
                    status: if busy { "working".into() } else { s.status.clone() },
                    item: match &item {
                        Some(id) => work_ref(id)?,
                        None => None,
                    },
                    doing: if busy { words } else { past(&words) },
                    action_at,
                    waiting_on: first_wait(&s.waiting_on),
                })
            })
            .collect::<Result<_>>()?;
        let (doing, bare) = if status == "working" {
            let doing = match subs.len() {
                0 => words,
                n => format!("{words} · {n} subagent{}", if n == 1 { "" } else { "s" }),
            };
            (doing.clone(), doing)
        } else {
            let bare = past(&words);
            (format!("{bare}, {}", ago(ctx.now, m.since.unwrap_or(m.last_seen_at))), bare)
        };
        let waiting_on = owner_wait.map(|w| owner(w)).or_else(|| m.waiting_on.first().cloned());
        let builder = subs.iter().filter(|s| s.kind == "builder").filter_map(|s| s.since).min();
        let eta = match (builder, typical) {
            (Some(since), Some(t)) if status == "working" => match t.checked_sub(ctx.now.secs_since(since) as u64) {
                Some(left) if left >= 60 => Some(mins(left)),
                _ => Some("past its usual time".into()),
            },
            _ => None,
        };
        let runs = r.runs(&RunQuery {
            session_id: Some(m.session_id.clone()),
            started_after: Some(ctx.now.minus(std::time::Duration::from_secs(86_400))),
            limit: Some(200),
            ..Default::default()
        })?;
        let tokens_today =
            runs.iter().map(|x| x.tokens_in + x.tokens_out + x.cache_read + x.cache_write).sum::<i64>() as u64;
        out.push(Card {
            handle: m.handle.clone(),
            session_id: m.session_id.clone(),
            status: status.into(),
            item,
            doing,
            bare,
            action_at,
            waiting_on,
            eta,
            subagents: subs.len() as u32,
            subs: sub_cards,
            tokens_today,
            weekly_pct: weekly,
            last_seen_at: m.last_seen_at,
        });
    }
    Ok(out)
}

/// What a member queued for a lease does: it waits for it, then runs its command.
fn queued(m: &RoomMember, words: String) -> String {
    match &m.queued {
        Some(lock) => format!("waiting for {lock}, then {words}"),
        None => words,
    }
}

/// "D-3 (owner): Ship it?" as a card says it: "you: Ship it?".
fn owner(wait: &str) -> String {
    format!("you: {}", wait.split_once("(owner): ").map(|(_, t)| t).unwrap_or(wait))
}

/// A member's first wait, the owner's first.
fn first_wait(waits: &[String]) -> Option<String> {
    waits.iter().find(|w| w.contains("(owner)")).map(|w| owner(w)).or_else(|| waits.first().cloned())
}

/// The item the session's own run was started on (`run start --work`), unless it has finished.
fn session_run_item(r: &dyn Reader, m: &RoomMember) -> Result<Option<String>> {
    let Some(run) = m.run_id.as_deref() else { return Ok(None) };
    let Some(run) = r.run(run)? else { return Ok(None) };
    let Some(w) = run.work_id else { return Ok(None) };
    Ok(r.work(&w)?.filter(|w| !matches!(w.stage, Stage::InProd | Stage::Cancelled)).map(|w| w.id))
}

fn emoji(status: &str) -> &'static str {
    match status {
        "working" => "🟢",
        "waiting" => "🟡",
        "resting" => "💤",
        "quiet" => "⚪",
        _ => "🔵",
    }
}

fn tokens(n: u64) -> String {
    match n {
        0 => "–".into(),
        n if n >= 1_000_000_000 => format!("{:.1}B", n as f64 / 1e9),
        n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6),
        n if n >= 1_000 => format!("{}k", n / 1000),
        n => n.to_string(),
    }
}

/// The owner's progress table, one short row per session.
pub fn table(cards: &[Card]) -> String {
    if cards.is_empty() {
        return "No live sessions.".into();
    }
    let mut rows = vec![
        "| | Session | On | Doing | Waits on | ETA | Tokens 24h |".to_string(),
        "|---|---|---|---|---|---|---|".into(),
    ];
    for c in cards {
        let on = c.item.as_ref().map(|w| format!("{} {}", w.id, w.stage.words())).unwrap_or_else(|| "–".into());
        let cell = |s: &str, n: usize| {
            let s = s.replace('|', "/");
            if s.chars().count() > n { format!("{}…", s.chars().take(n).collect::<String>()) } else { s }
        };
        rows.push(format!(
            "| {} | {} | {} | {} | {} | {} | {} |",
            emoji(&c.status),
            c.handle,
            on,
            cell(&c.doing, 40),
            cell(c.waiting_on.as_deref().unwrap_or("–"), 30),
            c.eta.as_deref().unwrap_or("–"),
            tokens(c.tokens_today)
        ));
        for sub in &c.subs {
            let on = sub.item.as_ref().map(|w| format!("{} {}", w.id, w.stage.words())).unwrap_or_else(|| "–".into());
            let name = sub.handle.rsplit('/').next().unwrap_or(&sub.handle);
            let waits = cell(sub.waiting_on.as_deref().unwrap_or("–"), 30);
            rows.push(format!("| | └ {name} | {on} | {} | {waits} | – | |", cell(&sub.doing, 40)));
        }
    }
    rows.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_read_as_plain_words_and_their_past_tense() {
        assert_eq!(plain("loom lock run heavy -- cargo test --locked"), "running the Rust tests");
        assert_eq!(plain("git push -u origin item-1-x"), "pushing");
        assert_eq!(plain("file.changed loom/src/domain/ops/cards.rs"), "editing cards.rs");
        assert_eq!(plain("cd /x && make"), "running make");
        assert_eq!(plain("./scripts/merge-when-green.sh 71"), "running merge-when-green");
        assert_eq!(plain("/opt/bin/terraformer apply"), "running terraformer");
        assert_eq!(plain("for f in a b; do wc -l $f; done"), "running a script");
        assert_eq!(plain("a"), "running a command");
        assert_eq!(plain("cd /w/loom && export A=1; cargo test --locked 2>&1 | tail -5"), "running the Rust tests");
        assert_eq!(plain("cd /r && git status | head"), "reading git history");
        assert_eq!(past("running the Rust tests"), "ran the Rust tests");
        assert_eq!(plain(""), "starting");
        assert_eq!(past(&plain("cd /w; export A=1")), "set up the shell");
        assert_eq!(plain("RUST_LOG=1 cargo test"), "running the Rust tests");
        assert_eq!(past("editing cards.rs"), "edited cards.rs");
    }

    // ITEM-316 review nit: a heredoc body or a quoted string is not a command ("ran the for ITEM-316").
    #[test]
    fn words_inside_a_heredoc_or_quotes_are_not_the_command() {
        let commit = "cd /w && git commit -q -F - <<'EOF'\nloom: the owner; the room | the board\nEOF";
        assert_eq!(plain(commit), "committing");
        assert_eq!(plain(r#"echo "a; the thing | more" && cargo test"#), "running the Rust tests");
        assert_eq!(plain("git commit -m 'fix: the room; the desk'"), "committing");
        assert_eq!(describe(commit, None, Some("ITEM-316")), "committing for ITEM-316");
    }

    // LOOM-284, seen on the board 2026-11-20: a call whose first line only set up the shell read "running cd".
    #[test]
    fn a_first_line_that_only_sets_up_is_not_the_step() {
        let call = "cd /w; export GH_TOKEN=*** auth token --user someone)\ngh pr checks 978 -R acme/app";
        assert_eq!(describe(call, None, Some("ITEM-116")), "waiting on CI for #978");
        assert_eq!(plain("cd /w; export A=1\nn=3\ncargo test --locked"), "running the Rust tests");
        assert_eq!(describe("cd /w; export A=1", None, Some("ITEM-116")), "setting up the shell for ITEM-116");
        assert_eq!(plain("cd /w\ngit commit -F - <<'EOF'\nfix: run the tests; then pnpm build\nEOF"), "committing");
    }

    #[test]
    fn the_table_is_one_short_row_per_session() {
        let c = Card {
            handle: "Kaze".into(),
            session_id: "s1".into(),
            status: "working".into(),
            item: None,
            doing: "running the Rust tests | and more".into(),
            bare: String::new(),
            action_at: None,
            waiting_on: None,
            eta: Some("~4 min".into()),
            subagents: 1,
            subs: Vec::new(),
            tokens_today: 7_300_000,
            weekly_pct: Some(40.0),
            last_seen_at: "2026-11-08T00:00:00.000Z".parse().unwrap(),
        };
        let t = table(&[c]);
        assert!(t.contains("| 🟢 | Kaze | – | running the Rust tests / and more | – | ~4 min | 7.3M |"), "{t}");
    }
}
