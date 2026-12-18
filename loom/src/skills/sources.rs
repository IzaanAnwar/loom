//! Where an audit reads from: the Claude config dirs and the Codex dir the owner chose (their transcripts, skills and
//! plugins), his configured projects' skills, and loom's own records joined to those sessions.

use std::collections::BTreeSet;
use std::path::PathBuf;

use super::history::Sessions;
use super::installed::{self, Root};
use super::{Inputs, claude_log, codex_log, record};
use crate::clock::Ts;
use crate::error::Result;
use crate::store::Reader;

/// The folders an audit reads as the owner's: only those he chose (`[skills]` or the command's flags).
pub struct Places {
    pub claude_dirs: Vec<PathBuf>,
    pub codex_dir: Option<PathBuf>,
    pub home: PathBuf,
    /// His projects, whose skill folders are read.
    pub projects: Vec<PathBuf>,
    /// The names the report may give a session's project: his projects' and repos' folder names.
    pub project_names: Vec<String>,
}

impl Places {
    /// Every skills folder an agent of his loads from.
    pub fn roots(&self) -> Vec<Root> {
        let mut roots: Vec<Root> = self.claude_dirs.iter().flat_map(|d| installed::claude_roots(d)).collect();
        if let Some(dir) = &self.codex_dir {
            roots.extend(installed::codex_roots(dir, &self.home));
        }
        roots.extend(installed::project_roots(&self.projects));
        roots
    }
}

pub fn gather(
    places: &Places,
    loom: Option<&dyn Reader>,
    since: Option<Ts>,
    private_words: Vec<String>,
) -> Result<Inputs> {
    let mut sessions = Sessions::new();
    for dir in &places.claude_dirs {
        claude_log::read_all(dir, since, &mut sessions);
    }
    if let Some(dir) = &places.codex_dir {
        codex_log::read_all(dir, since, &mut sessions);
    }
    let (mistakes, changes) = match loom {
        Some(r) => {
            record::add_invocations(r, since, &mut sessions)?;
            (record::mistakes(r, since, &sessions)?, record::changes(r)?)
        }
        None => (Vec::new(), Vec::new()),
    };
    let mut known: BTreeSet<String> = places.project_names.iter().cloned().collect();
    known.extend(places.projects.iter().filter_map(|d| d.file_name()).map(|n| n.to_string_lossy().to_string()));
    for s in sessions.values_mut() {
        s.sort();
        s.label(&known);
    }
    Ok(Inputs {
        skills: installed::discover(&places.roots()),
        sessions,
        mistakes,
        changes,
        home: places.home.clone(),
        private_words,
        since,
        transcripts: places.claude_dirs.iter().chain(&places.codex_dir).cloned().collect(),
    })
}
