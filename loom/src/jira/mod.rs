//! Jira as the team's shared high-level view (CER-480). One way out: each loom parent (an item with children) and each
//! item marked for Jira becomes one issue in the configured project, its loom-owned fields written from events
//! through the user's own `acli` login. One way back, read-only: the project's issues this board doesn't own become
//! external work (the team lane, `loom coord`), and comments naming a session reach it as room messages. Jira never
//! sets a loom state and never creates a loom item. Off until `[jira] project` is set.

pub mod about;
pub mod acli;
pub mod adf;
pub mod brief;
pub mod card;
pub mod map;
pub mod progress;
pub mod respect;
pub mod sync;

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::clock::{Ts, parse_duration};
use crate::config::Config;
use crate::domain::model::Stage;
use crate::error::{Error, Result};
use crate::gh::pipeline::{Feed, SyncHealth};
use crate::store::Reader;

pub const ACTOR: &str = "service:jira";
/// `SyncHealth` of the Jira sync.
pub const HEALTH_KEY: &str = "sync.jira";
/// The last read-back of issues this board doesn't own (`Vec<External>`).
pub const EXTERNAL_KEY: &str = "jira.external";

pub const FEED: Feed = Feed {
    name: "Jira",
    tool: "acli",
    retry: "`loom sync jira`",
    sign_in: "`acli jira auth status`, then `acli jira auth login --web`",
    stale_data: "the team's Jira cards and their read-back",
    who_starts: "loom serve syncs it on [jira] interval",
    empty: "the last syncs read no issues",
    loud_at_once: true,
};

/// `[jira]` in loom.toml. An unknown key is an error, not silently ignored: a typo would leave a rule unset.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct JiraConfig {
    /// The Atlassian site `acli` is signed in to (`acme.atlassian.net`); a sync refuses to write to another one.
    pub site: String,
    /// The project key; empty keeps the sync off.
    pub project: String,
    /// This board's name in Jira (the label `loom-board-<board>`); `[self] id` when empty. Unique per loom board.
    pub board: String,
    /// The issue type of new cards.
    #[serde(rename = "type")]
    pub issue_type: String,
    /// Labels on every card besides the board's, the item id, its repos, areas and releases.
    pub labels: Vec<String>,
    interval: String,
    /// At most this many Jira writes per sync; the rest wait for the next.
    pub max_writes: u32,
    /// Stage (`building`, `in_pr`, `on_qa`, `qa_verified`, `in_prod`, `cancelled`, ...) to the Jira status name.
    pub status: BTreeMap<String, String>,
    /// Person id (`[self]`, `[team]`) to their Jira account id (`712020:…`; an email can't be compared with an
    /// issue's assignee, so it is refused).
    pub accounts: BTreeMap<String, String>,
    /// Issues carrying any of these labels never come back into loom (no external work, no coordination) and are
    /// never linked or written, such as a backlog kept from before loom.
    pub ignore_labels: Vec<String>,
    /// Repos (`[gh.repos]` keys or names) and areas whose items never get a card: work that isn't the team's
    /// product, such as the tooling repo itself.
    pub skip_repos: Vec<String>,
    pub skip_areas: Vec<String>,
}

impl Default for JiraConfig {
    fn default() -> JiraConfig {
        JiraConfig {
            site: String::new(),
            project: String::new(),
            board: String::new(),
            issue_type: "Task".into(),
            labels: Vec::new(),
            interval: "5m".into(),
            max_writes: 20,
            status: BTreeMap::new(),
            accounts: BTreeMap::new(),
            skip_repos: Vec::new(),
            skip_areas: Vec::new(),
            ignore_labels: Vec::new(),
        }
    }
}

impl JiraConfig {
    pub fn enabled(&self) -> bool {
        !self.project.is_empty()
    }

    pub fn interval(&self) -> Result<Duration> {
        parse_duration(&self.interval)
    }

    /// The project, board and labels as Jira will see them, refused unless each is a plain name: they go into JQL.
    pub fn check(&self, cfg: &Config) -> Result<()> {
        if !self.enabled() {
            return Err(Error::usage(NOT_SET_UP));
        }
        if !is_project(&self.project) {
            return Err(Error::usage(format!(
                "loom.toml [jira] project is not a Jira project key: {:?}",
                self.project
            )));
        }
        if self.site.is_empty() || !self.site.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.')) {
            return Err(Error::usage("loom.toml [jira] site must be your Atlassian site, such as acme.atlassian.net"));
        }
        for l in self.labels.iter().chain(&self.ignore_labels).chain([&self.board_label(cfg)]) {
            if !is_label(l) {
                return Err(Error::usage(format!("not a plain Jira label in loom.toml [jira]: {l:?}")));
            }
        }
        for (stage, status) in &self.status {
            if stage.parse::<Stage>().is_err() {
                return Err(Error::usage(format!(
                    "loom.toml [jira.status] {stage:?} is not a stage (planned, building, in_pr, merged, on_qa, \
                     qa_verified, in_prod, cancelled)"
                )));
            }
            if status.trim() != status {
                return Err(Error::usage(format!(
                    "loom.toml [jira.status] {stage}: {status:?} must be the status name exactly as Jira spells it"
                )));
            }
        }
        let people: Vec<String> = cfg.people().iter().map(|p| p.id.clone()).collect();
        for (person, account) in &self.accounts {
            if !people.contains(person) {
                return Err(Error::usage(format!(
                    "loom.toml [jira.accounts] {person:?} is not [self] or a [team] member's id"
                )));
            }
            if account.contains('@') || account.trim().is_empty() {
                return Err(Error::usage(format!(
                    "loom.toml [jira.accounts] {person}: use the Jira account id (712020:…), not {account:?}"
                )));
            }
        }
        self.interval()?;
        Ok(())
    }

    pub fn board(&self, cfg: &Config) -> String {
        if self.board.is_empty() { cfg.me.id.clone() } else { self.board.clone() }
    }

    pub fn board_label(&self, cfg: &Config) -> String {
        format!("{BOARD_PREFIX}{}", self.board(cfg))
    }

    pub fn status_for(&self, stage: Stage) -> Option<&str> {
        self.status.get(stage.as_str()).map(String::as_str).filter(|s| !s.is_empty())
    }

    /// Whether `[jira] skip_repos` or `skip_areas` keep this item out of Jira.
    pub fn skips(&self, cfg: &Config, repo: Option<&str>, areas: &[String]) -> bool {
        let names = |r: &str| {
            let full = cfg.gh.resolve_service(r).map(|(k, n)| vec![k, n]).unwrap_or_default();
            std::iter::once(r.to_string()).chain(full).collect::<Vec<_>>()
        };
        let repo_hit = repo.is_some_and(|r| {
            let mine = names(r);
            self.skip_repos.iter().any(|s| names(s).iter().any(|n| mine.iter().any(|m| m.eq_ignore_ascii_case(n))))
        });
        repo_hit || areas.iter().any(|a| self.skip_areas.iter().any(|s| s.eq_ignore_ascii_case(a)))
    }

    pub fn browse_url(&self, key: &str) -> String {
        format!("https://{}/browse/{key}", self.site)
    }

    /// The person whose Jira account this is.
    pub fn person_of(&self, account: &str) -> Option<&str> {
        self.accounts.iter().find(|(_, a)| a.eq_ignore_ascii_case(account)).map(|(p, _)| p.as_str())
    }
}

pub const BOARD_PREFIX: &str = "loom-board-";
/// The tool's own name as a label: old cards carry it; new cards never get it (CER-507).
pub const TOOL_LABEL: &str = "loom";
pub const NOT_SET_UP: &str = "Jira sync is off: set `[jira] project` and `site` in your loom config \
     (`loom config set jira.project <KEY>`, `loom config set jira.site <site>`)";

/// `ABC`, `AB2_X`.
pub fn is_project(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(|f| f.is_ascii_uppercase())
        && c.all(|x| x.is_ascii_uppercase() || x.is_ascii_digit() || x == '_')
}

/// `ABC-12`.
pub fn is_key(s: &str) -> bool {
    s.rsplit_once('-').is_some_and(|(p, n)| is_project(p) && !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// Jira labels can't hold spaces; loom's are plain names.
pub fn is_label(s: &str) -> bool {
    !s.is_empty() && s.len() <= 255 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// A name as a label: spaces become `-`, anything else not plain is dropped.
pub fn as_label(s: &str) -> Option<String> {
    let l: String = s
        .trim()
        .chars()
        .map(|c| if c.is_whitespace() { '-' } else { c })
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    is_label(&l).then_some(l)
}

/// One issue of the project this board doesn't own, as the last sync read it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct External {
    pub key: String,
    pub url: String,
    pub summary: String,
    pub status: String,
    /// `new`, `indeterminate` or `done`: Jira's status category.
    pub category: String,
    pub issue_type: String,
    pub assignee: Option<String>,
    /// The `[jira.accounts]` person it is assigned to.
    pub person: Option<String>,
    pub labels: Vec<String>,
    /// `[gh.repos]` keys its labels name.
    pub repos: Vec<String>,
    /// The other loom board that owns it, from its `loom-board-` label.
    pub board: Option<String>,
}

impl External {
    pub fn open(&self) -> bool {
        self.category != "done"
    }
}

/// The external issues the last sync read.
pub fn external(r: &dyn Reader) -> Result<Vec<External>> {
    Ok(r.meta(EXTERNAL_KEY)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
}

/// The Jira sync's stall warning, or none while it is off.
pub fn stale_warning(r: &dyn Reader, cfg: &Config, now: Ts) -> Result<Option<String>> {
    if !cfg.jira.enabled() {
        return Ok(None);
    }
    let after = crate::domain::ops::settings::duration(r, cfg, crate::gh::pipeline::STALE_KEY)?;
    let after = after.max(cfg.jira.interval()? * 3);
    Ok(SyncHealth::read_at(r, HEALTH_KEY)?.stalled_for(&FEED, now, after))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_projects_and_labels_are_plain_names() {
        assert!(is_project("ENG") && is_project("AB2_X") && !is_project("eng") && !is_project("E\"NG"));
        assert!(is_key("ENG-12") && !is_key("ENG-") && !is_key("ENG-1x") && !is_key("eng-1"));
        assert_eq!(as_label("email security").as_deref(), Some("email-security"));
        assert_eq!(as_label("a\"b").as_deref(), Some("ab"));
        assert_eq!(as_label("  "), None);
    }
}
