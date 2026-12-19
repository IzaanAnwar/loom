//! `loom skills audit`: facts about every installed skill, from the agents' transcripts in the folders the owner chose
//! and loom's own records of those sessions. Which skills are used, where and when; which the owner asked for and did
//! not get; the mistakes recorded with each loaded against the sessions that could have loaded it and did not; which
//! overlap; what each costs in context; and which are worth shipping in loom. Numbers come from here, never from a
//! model's impression; the `audit-skills` skill reads them.

pub mod archive;
pub mod asks;
pub mod catalog;
pub mod changes;
pub mod claude_log;
pub mod codex_log;
pub mod frontmatter;
pub mod held;
pub mod history;
pub mod installed;
pub mod licence;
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

use self::catalog::{ArchivedSkill, Catalog, History, PathSpan};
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
    /// Skills under several ids with the same text: one skill in practice, each group once.
    pub same_text: Vec<SameText>,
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
    /// The other ids whose text is exactly this one's (`Report::same_text`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub same_text_as: Vec<String>,
    #[serde(flatten)]
    pub usage: Usage,
    pub asked: usize,
    pub asked_not_used: usize,
    #[serde(flatten)]
    pub effects: Effects,
    pub tokens: u64,
    pub description_chars: usize,
    pub flags: Vec<&'static str>,
}

/// Ids whose text is the same, and the uses of them all: a read of one copy counts for the copy read.
#[derive(Debug, Serialize)]
pub struct SameText {
    pub members: Vec<String>,
    pub uses: usize,
}

#[derive(Debug, Serialize)]
pub struct GoneRow {
    pub skill: String,
    #[serde(flatten)]
    pub usage: Usage,
}

pub fn audit(inp: &Inputs) -> Report {
    let cat = Catalog::new(&inp.skills, &inp.home, &history(&inp.changes));
    let resolved = turns::resolve_all(&cat, &inp.sessions);
    let all_turns = turns::turns(&inp.sessions, &resolved);
    let asks = turns::asks(&cat, &inp.sessions, &resolved);
    let (usage, came_in, gone) = stats::usage(&cat, &inp.sessions, &resolved);
    let baseline = stats::baseline(&inp.sessions, &inp.mistakes);
    let overlaps = overlap::overlaps(&inp.skills, &stats::together(&all_turns));
    let overlapping: BTreeSet<&str> = overlaps.iter().flat_map(|o| [o.a.as_str(), o.b.as_str()]).collect();
    let shipped: BTreeSet<String> =
        inp.skills.iter().filter(|s| s.plugin.as_deref() == Some(ship::LOOM_PLUGIN)).map(|s| s.name.clone()).collect();
    let groups = same_text(&inp.skills);
    let group_of = |i: usize| groups.iter().find(|g| g.contains(&i)).map(Vec::as_slice).unwrap_or_default();
    let mut rows = Vec::new();
    let mut ship = Vec::new();
    for (i, skill) in inp.skills.iter().enumerate() {
        let group = group_of(i);
        let group_used = group.iter().any(|&j| usage[j].uses > 0);
        let u = usage[i].clone();
        let effects = stats::effects(&cat, i, &came_in[i], &inp.sessions, &inp.mistakes);
        let mine: Vec<&Ask> = asks.iter().filter(|a| a.skill == skill.id).collect();
        let missed = mine.iter().filter(|a| !a.used).count();
        ship.extend(ship::candidate(skill, &u, &effects, &inp.private_words, &shipped));
        let flags = flags(&u, &effects, missed, overlapping.contains(skill.id.as_str()), group_used);
        rows.push(Row {
            id: skill.id.clone(),
            origin: skill.origin,
            path: tilde(&skill.path, &inp.home),
            copies: skill
                .copies
                .iter()
                .map(|c| format!("{}{}", tilde(&c.path, &inp.home), if c.same_text { "" } else { " (differs)" }))
                .collect(),
            same_text_as: group.iter().filter(|&&j| j != i).map(|&j| inp.skills[j].id.clone()).collect(),
            usage: u,
            asked: mine.len(),
            asked_not_used: missed,
            effects,
            tokens: skill.bytes.div_ceil(BYTES_PER_TOKEN),
            description_chars: skill.description.chars().count(),
            flags,
        });
    }
    rows.sort_by(|a, b| b.usage.uses.cmp(&a.usage.uses).then(a.id.cmp(&b.id)));
    ship.sort_by(|a, b| b.sessions.cmp(&a.sessions).then(b.uses.cmp(&a.uses)));
    let changes = inp
        .changes
        .iter()
        .map(|c| {
            let mut e = changes::effect(c, &cat, &resolved, &asks, &inp.mistakes);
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
        same_text: groups
            .iter()
            .map(|g| SameText {
                members: g.iter().map(|&j| inp.skills[j].id.clone()).collect(),
                uses: g.iter().map(|&j| usage[j].uses).sum(),
            })
            .collect(),
        gone: gone.into_iter().map(|(skill, usage)| GoneRow { skill, usage }).collect(),
        ship,
        changes,
    }
}

/// What loom's record of archives and restores says: the skills archived and not restored since (their text read
/// from the archive, to tell a Codex read of one), and which skill each moved folder held when. Each change's
/// `files` are (from, to) pairs of folders.
fn history(changes: &[Change]) -> History {
    let mut ordered: Vec<&Change> = changes.iter().collect();
    ordered.sort_by_key(|c| c.at);
    let mut archived: BTreeMap<String, ArchivedSkill> = BTreeMap::new();
    let mut spans: Vec<PathSpan> = Vec::new();
    for c in ordered {
        let pairs = c.files.as_chunks::<2>().0.iter().map(|[from, to]| (PathBuf::from(from), PathBuf::from(to)));
        match c.change.as_str() {
            "archive" => {
                let mut text = String::new();
                for (from, to) in pairs {
                    spans.push(PathSpan { dir: from, id: c.skill.clone(), from: None, until: Some(c.at) });
                    if text.is_empty() {
                        text = std::fs::read_to_string(to.join("SKILL.md")).unwrap_or_default();
                    }
                    spans.push(PathSpan { dir: to, id: c.skill.clone(), from: Some(c.at), until: None });
                }
                archived.insert(c.skill.clone(), ArchivedSkill { id: c.skill.clone(), text });
            }
            "restore" => {
                for (from, to) in pairs {
                    let open = spans.iter_mut().filter(|s| s.dir == from && s.until.is_none());
                    open.for_each(|s| s.until = Some(c.at));
                    spans.push(PathSpan { dir: to, id: c.skill.clone(), from: Some(c.at), until: None });
                }
                archived.remove(&c.skill);
            }
            _ => {}
        }
    }
    History { archived: archived.into_values().collect(), spans }
}

/// Groups of skills (indexes) under different ids whose text is the same.
fn same_text(skills: &[Skill]) -> Vec<Vec<usize>> {
    let mut by_text: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, s) in skills.iter().enumerate() {
        by_text.entry(s.text.as_str()).or_default().push(i);
    }
    by_text.into_values().filter(|g| g.len() > 1).collect()
}

/// `group_used`: another id with the same text was used, so this one is a copy in use, never unused.
fn flags(u: &Usage, e: &Effects, missed: usize, overlapping: bool, group_used: bool) -> Vec<&'static str> {
    let mut f = Vec::new();
    if u.uses == 0 {
        f.push(if group_used { "copy_in_use" } else { "unused" });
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

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{Inputs, audit};
    use crate::skills::history::{Log, Session, Sessions, Use, UseHow};
    use crate::skills::installed::Origin;
    use crate::skills::turns::tests::skill;

    #[test]
    fn identical_copies_are_one_group_and_a_used_one_is_never_unused() {
        let text = "---\nname: dup\ndescription: Draft the weekly status digest from merged work.\n---\n";
        let mut dup = skill("dup", None, "/h/.codex");
        (dup.origin, dup.path, dup.text) = (Origin::Codex, PathBuf::from("/h/.codex/skills/dup/SKILL.md"), text.into());
        let mut plugin = skill("dup", Some("acme"), "/h/.claude");
        plugin.text = text.into();
        let mut s = Session::new("s", Log::Codex, Path::new("/h/.codex"));
        let how = UseHow::Read { shown: format!("Exit code: 0\nOutput:\n{text}") };
        s.uses.push(Use {
            at: "2026-11-01T09:00:00Z".parse().unwrap(),
            skill: "/h/.codex/skills/dup/SKILL.md".into(),
            how,
        });
        let r = audit(&Inputs {
            skills: vec![dup, plugin],
            sessions: Sessions::from([("s".to_string(), s)]),
            mistakes: Vec::new(),
            changes: Vec::new(),
            home: PathBuf::from("/h"),
            private_words: Vec::new(),
            since: None,
            transcripts: Vec::new(),
        });
        let row = |id: &str| r.skills.iter().find(|x| x.id == id).unwrap();
        assert_eq!(row("dup").usage.uses, 1, "the read of its own path counts");
        assert_eq!(row("acme:dup").flags, ["copy_in_use"], "its copy is used: nothing to archive");
        assert_eq!(row("acme:dup").same_text_as, ["dup"]);
        assert_eq!(r.same_text.len(), 1, "one group, reported once");
        assert_eq!((r.same_text[0].members.len(), r.same_text[0].uses), (2, 1));
        assert!(r.overlaps.is_empty(), "the pair is the group, not an overlap");
    }
}
