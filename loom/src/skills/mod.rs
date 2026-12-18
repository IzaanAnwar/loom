//! `loom skills audit`: facts about every installed skill, from loom's own records and the agents' transcripts.
//! Which skills are used, where and when; which the owner asked for and did not get; what followed each against the
//! turns without it; which overlap; which no prompt reaches; what each costs in context; and which are worth
//! shipping in loom. Numbers come from here, never from a model's impression; the `audit-skills` skill reads them.

pub mod archive;
pub mod asks;
pub mod catalog;
pub mod changes;
pub mod claude_log;
pub mod codex_log;
pub mod frontmatter;
pub mod history;
pub mod installed;
pub mod overlap;
pub mod record;
pub mod ship;
pub mod sources;
pub mod stats;
pub mod text;
pub mod turns;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Serialize;

use self::catalog::{ArchivedSkill, Catalog};
use self::history::{Log, Sessions};
use self::installed::{Origin, Skill};
use self::record::{Change, MistakeFact};
use self::stats::{Baseline, Effects, Usage};
use self::turns::Ask;
use crate::clock::Ts;

/// A rough count of the tokens a file takes in context: four bytes each.
pub const BYTES_PER_TOKEN: u64 = 4;

/// What one audit reads.
pub struct Inputs {
    pub skills: Vec<Skill>,
    pub sessions: Sessions,
    pub mistakes: Vec<MistakeFact>,
    pub changes: Vec<Change>,
    pub home: PathBuf,
    /// Values from the config (the owner's names and logins, org, repos, the item prefix) that make a skill private.
    pub private_words: Vec<String>,
    pub since: Option<Ts>,
    /// The account and Codex folders whose transcripts were read, as the owner chose them.
    pub transcripts: Vec<PathBuf>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<Ts>,
    pub read: Read,
    pub baseline: Baseline,
    pub skills: Vec<Row>,
    /// Every time the owner asked for a skill that did not come in within the ask window.
    pub asked_not_used: Vec<Ask>,
    pub overlaps: Vec<overlap::Overlap>,
    /// Invoked but not installed now: each skill archived through loom, and one row counting every other name.
    pub gone: Vec<GoneRow>,
    pub ship: Vec<ship::Candidate>,
    pub changes: Vec<changes::ChangeEffect>,
}

/// How much history the audit read.
#[derive(Debug, Default, Serialize)]
pub struct Read {
    /// The folders whose transcripts were read (`~/`); none when the owner chose none.
    pub from: Vec<String>,
    pub sessions: BTreeMap<String, usize>,
    pub prompts: usize,
    pub invocations: usize,
    pub mistakes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first: Option<Ts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last: Option<Ts>,
}

#[derive(Debug, Serialize)]
pub struct Row {
    pub id: String,
    pub origin: Origin,
    /// With the home folder as `~`.
    pub path: String,
    /// The same id elsewhere (another account, Codex), `(differs)` when its text is not this one's.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub copies: Vec<String>,
    #[serde(flatten)]
    pub usage: Usage,
    pub asked: usize,
    pub asked_not_used: usize,
    #[serde(flatten)]
    pub effects: Effects,
    pub tokens: u64,
    pub description_chars: usize,
    /// The owner's prompts its description (or its name) could be picked for.
    pub reachable_prompts: usize,
    pub flags: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct GoneRow {
    pub skill: String,
    #[serde(flatten)]
    pub usage: Usage,
}

pub fn audit(inp: &Inputs) -> Report {
    let cat = Catalog::new(&inp.skills, &inp.home, &archived(&inp.changes));
    let all_turns = turns::turns(&cat, &inp.sessions);
    let asks = turns::asks(&cat, &inp.sessions);
    let (usage, gone) = stats::usage(&cat, &inp.sessions);
    let mut all_ids: BTreeSet<&str> = inp.sessions.keys().map(String::as_str).collect();
    all_ids.extend(inp.mistakes.iter().filter_map(|m| m.session.as_deref()));
    let sessions_all = all_ids.len();
    let baseline = stats::baseline(&all_turns, &inp.mistakes, sessions_all);
    let prompts: Vec<&str> = inp.sessions.values().flat_map(|s| s.prompts.iter().map(|p| p.text.as_str())).collect();
    let reachable = overlap::reachable(&inp.skills, &prompts);
    let overlaps = overlap::overlaps(&inp.skills, &stats::together(&all_turns));
    let overlapping: BTreeSet<&str> = overlaps.iter().flat_map(|o| [o.a.as_str(), o.b.as_str()]).collect();
    let shipped: BTreeSet<String> =
        inp.skills.iter().filter(|s| s.plugin.as_deref() == Some(ship::LOOM_PLUGIN)).map(|s| s.name.clone()).collect();
    let mut rows = Vec::new();
    let mut ship = Vec::new();
    for (i, skill) in inp.skills.iter().enumerate() {
        let u = usage[i].clone();
        let effects = stats::effects(&cat, i, &all_turns, &inp.mistakes, u.sessions, sessions_all);
        let mine: Vec<&Ask> = asks.iter().filter(|a| a.skill == skill.id).collect();
        let missed = mine.iter().filter(|a| !a.used).count();
        let usage_for_ship = ship::Usage {
            uses: u.uses,
            sessions: u.sessions,
            corrected_rate: effects.corrected_rate,
            harmful: effects.looks_harmful,
        };
        ship.extend(ship::candidate(skill, &usage_for_ship, baseline.corrected_rate, &inp.private_words, &shipped));
        let flags = flags(&u, &effects, missed, reachable[i], overlapping.contains(skill.id.as_str()));
        rows.push(Row {
            id: skill.id.clone(),
            origin: skill.origin,
            path: tilde(&skill.path, &inp.home),
            copies: skill
                .copies
                .iter()
                .map(|c| format!("{}{}", tilde(&c.path, &inp.home), if c.same_text { "" } else { " (differs)" }))
                .collect(),
            usage: u,
            asked: mine.len(),
            asked_not_used: missed,
            effects,
            tokens: skill.bytes.div_ceil(BYTES_PER_TOKEN),
            description_chars: skill.description.chars().count(),
            reachable_prompts: reachable[i],
            flags,
        });
    }
    rows.sort_by(|a, b| b.usage.uses.cmp(&a.usage.uses).then(a.id.cmp(&b.id)));
    ship.sort_by(|a, b| b.sessions.cmp(&a.sessions).then(b.uses.cmp(&a.uses)));
    let changes = inp
        .changes
        .iter()
        .map(|c| {
            let mut e = changes::effect(c, &cat, &inp.sessions, &asks, &all_turns);
            e.change.files = e.change.files.iter().map(|f| tilde(Path::new(f), &inp.home)).collect();
            e
        })
        .collect();
    Report {
        since: inp.since,
        read: read(inp),
        baseline,
        skills: rows,
        asked_not_used: asks.into_iter().filter(|a| !a.used).collect(),
        overlaps,
        gone: gone.into_iter().map(|(skill, usage)| GoneRow { skill, usage }).collect(),
        ship,
        changes,
    }
}

/// The skills an audit archived and nothing restored since, from the record of changes: each archive's `files` are
/// (from, to) pairs, the folders it was installed in first.
fn archived(changes: &[Change]) -> Vec<ArchivedSkill> {
    let mut by_id: BTreeMap<String, ArchivedSkill> = BTreeMap::new();
    let mut ordered: Vec<&Change> = changes.iter().collect();
    ordered.sort_by_key(|c| c.at);
    for c in ordered {
        let id = c.skill.clone();
        match c.change.as_str() {
            "archive" => {
                let folders = c.files.iter().step_by(2).map(PathBuf::from).collect();
                by_id.insert(id.clone(), ArchivedSkill { id, folders });
            }
            "restore" => {
                by_id.remove(&id);
            }
            _ => {}
        }
    }
    by_id.into_values().collect()
}

fn flags(u: &Usage, e: &Effects, missed: usize, reachable: usize, overlapping: bool) -> Vec<&'static str> {
    let mut f = Vec::new();
    if u.uses == 0 {
        f.push("unused");
    }
    if u.uses == 0 && reachable == 0 {
        f.push("never_triggered");
    }
    if missed > 0 {
        f.push("asked_not_used");
    }
    if e.looks_harmful {
        f.push("looks_harmful");
    }
    if overlapping {
        f.push("overlaps");
    }
    f
}

fn read(inp: &Inputs) -> Read {
    let from = inp.transcripts.iter().map(|d| tilde(d, &inp.home)).collect();
    let mut r = Read { from, mistakes: inp.mistakes.len(), ..Default::default() };
    for s in inp.sessions.values() {
        let log = match s.log {
            Log::Claude => "claude",
            Log::Codex => "codex",
            Log::Loom => "loom_events",
        };
        *r.sessions.entry(log.into()).or_default() += 1;
        r.prompts += s.prompts.len();
        r.invocations += s.uses.len();
        let times = s.prompts.iter().map(|p| p.at).chain(s.uses.iter().map(|u| u.at));
        for t in times {
            r.first = Some(r.first.map_or(t, |f| f.min(t)));
            r.last = Some(r.last.map_or(t, |l| l.max(t)));
        }
    }
    r
}

/// `path` with the home folder written `~`, so the report names no user folder.
pub fn tilde(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}
