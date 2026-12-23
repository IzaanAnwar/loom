//! Which key an item takes, from the projects in `[work.projects]`, and the rules a key keeps.

use std::collections::BTreeSet;

use crate::config::{Config, ProjectConfig};
use crate::error::{Error, Result};
use crate::gh::GhConfig;

/// What other loom ids start with (decisions, messages, mistakes and their classes, releases, holds, findings,
/// flakes, rules, pins, waits, …): an item key that is one of them would make `D-3` read as an item.
const RESERVED: &[&str] = &["A", "CC", "D", "F", "FL", "H", "LT", "M", "MC", "MD", "MK", "P", "R", "REL", "W"];
const KEY_MAX: usize = 10;

/// The keys as loom writes them, upper case: `item` and `ITEM` are one key, one counter and one set of ids.
pub fn normalize(cfg: &mut Config) {
    cfg.work.prefix.make_ascii_uppercase();
    for p in cfg.work.projects.values_mut() {
        p.key.make_ascii_uppercase();
    }
}

/// The key of `id` (`LOOM` of `LOOM-12`).
pub fn key_of(id: &str) -> &str {
    id.rsplit_once('-').map_or(id, |(k, _)| k)
}

/// An id's number, as a counter holds it: `ITEM-01` and `ITEM-1` are both 1.
pub fn number_of(id: &str) -> Option<i64> {
    id.rsplit_once('-').and_then(|(_, n)| n.parse::<i64>().ok()).filter(|n| *n > 0)
}

/// The key an item in `repo` takes: its project's, else `[work] prefix`.
pub fn key_for_repo<'a>(cfg: &'a Config, repo: Option<&str>) -> &'a str {
    repo.and_then(|r| project_of(cfg, r)).map_or(cfg.work.prefix.as_str(), |(_, p)| p.key.as_str())
}

/// The project `repo` belongs to, by name.
pub fn project_of<'a>(cfg: &'a Config, repo: &str) -> Option<(&'a str, &'a ProjectConfig)> {
    let name = repo_name(&cfg.gh, repo);
    cfg.work
        .projects
        .iter()
        .find(|(_, p)| p.repos.iter().any(|r| repo_name(&cfg.gh, r) == name))
        .map(|(n, p)| (n.as_str(), p))
}

/// The project called `name`.
pub fn project<'a>(cfg: &'a Config, name: &str) -> Result<&'a ProjectConfig> {
    cfg.work.projects.get(name).ok_or_else(|| {
        let known: Vec<&str> = cfg.work.projects.keys().map(String::as_str).collect();
        Error::usage(format!("no project {name:?} in [work.projects] (projects: {})", list(&known)))
    })
}

/// A repo as one name whichever way it is written: a `[gh.repos]` key, a repo name or an `owner/name`.
fn repo_name(gh: &GhConfig, spec: &str) -> String {
    gh.resolve(spec).map_or_else(|| GhConfig::repo_name(spec).to_string(), |(_, name)| name).to_ascii_lowercase()
}

fn list(items: &[&str]) -> String {
    if items.is_empty() { "none".into() } else { items.join(", ") }
}

/// Refuses keys that can't be read back (empty, not a letter then letters and digits, longer than ten, another
/// loom id's prefix), two projects with one key, and a repo in two projects.
pub fn validate(cfg: &Config) -> Result<()> {
    check_key("[work] prefix", &cfg.work.prefix)?;
    let mut keys: Vec<(&str, &str)> = Vec::new();
    let mut repos: Vec<(String, &str)> = Vec::new();
    for (name, p) in &cfg.work.projects {
        check_key(&format!("[work.projects.{name}] key"), &p.key)?;
        if let Some((other, _)) = keys.iter().find(|(_, k)| k.eq_ignore_ascii_case(&p.key)) {
            return Err(Error::usage(format!(
                "loom.toml [work.projects.{name}] and [work.projects.{other}] both take the key {:?}: give each its own",
                p.key
            )));
        }
        keys.push((name, &p.key));
        let mut own = BTreeSet::new();
        for r in &p.repos {
            let repo = repo_name(&cfg.gh, r);
            if let Some((_, other)) = repos.iter().find(|(seen, o)| *seen == repo && *o != name) {
                return Err(Error::usage(format!(
                    "loom.toml: repo {r:?} is in both [work.projects.{other}] and [work.projects.{name}]; an item's \
                     key comes from its repo's one project"
                )));
            }
            if own.insert(repo.clone()) {
                repos.push((repo, name));
            }
        }
    }
    Ok(())
}

/// `word` has a key's shape: a letter, then letters or digits, at most ten.
pub fn key_shaped(word: &str) -> bool {
    word.len() <= KEY_MAX
        && word.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && word.bytes().all(|c| c.is_ascii_alphanumeric())
}

fn check_key(what: &str, key: &str) -> Result<()> {
    if !key_shaped(key) {
        return Err(Error::usage(format!(
            "loom.toml {what} {key:?}: a key is a letter, then letters or digits, at most {KEY_MAX} (LOOM, APP2)"
        )));
    }
    if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(key)) {
        return Err(Error::usage(format!(
            "loom.toml {what} {key:?}: {key}-n already names other loom records ({}); pick another key",
            RESERVED.join(", ")
        )));
    }
    Ok(())
}
