//! Where an audit reads from: the Claude config dirs (their transcripts, skills and plugins), Codex's dir (its
//! sessions and skills), the projects those sessions ran in (their skills), and loom's own records.

use std::collections::BTreeSet;
use std::path::PathBuf;

use super::history::Sessions;
use super::installed::{self, Root};
use super::{Inputs, claude_log, codex_log, record};
use crate::clock::Ts;
use crate::error::Result;
use crate::store::Reader;
use crate::store::search::SearchDb;

pub struct Places {
    pub claude_dirs: Vec<PathBuf>,
    pub codex_dir: Option<PathBuf>,
    pub home: PathBuf,
}

/// What loom recorded, for `gather`: its store, and the search index of the owner's prompts.
pub struct Loom<'a> {
    pub reader: &'a dyn Reader,
    pub search: Option<&'a SearchDb>,
}

pub fn gather(places: &Places, loom: Option<Loom>, since: Option<Ts>, private_words: Vec<String>) -> Result<Inputs> {
    let mut sessions = Sessions::new();
    for dir in &places.claude_dirs {
        claude_log::read_all(dir, since, &mut sessions);
    }
    if let Some(dir) = &places.codex_dir {
        codex_log::read_all(dir, since, &mut sessions);
    }
    let (mistakes, changes) = match loom {
        Some(l) => {
            record::add_gone_sessions(l.reader, l.search, since, &mut sessions)?;
            (record::mistakes(l.reader, since)?, record::changes(l.reader)?)
        }
        None => (Vec::new(), Vec::new()),
    };
    sessions.values_mut().for_each(|s| s.sort());
    let cwds: BTreeSet<PathBuf> = sessions.values().filter_map(|s| s.cwd.clone()).collect();
    let mut roots: Vec<Root> = places.claude_dirs.iter().flat_map(|d| installed::claude_roots(d)).collect();
    if let Some(dir) = &places.codex_dir {
        roots.extend(installed::codex_roots(dir, &places.home));
    }
    roots.extend(installed::project_roots(&cwds, &places.home));
    Ok(Inputs {
        skills: installed::discover(&roots),
        sessions,
        mistakes,
        changes,
        home: places.home.clone(),
        private_words,
        since,
    })
}
