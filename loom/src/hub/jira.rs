//! The hub keeps Jira in sync once for the whole team (CER-561), instead of every laptop: one card per team
//! outcome, its status moved from the rolled-up stage. It goes through the Atlassian CLI (`acli`) as the laptop's
//! sync does; the hub's host signs it in once.

use std::time::Duration;

use serde::Serialize;
use serde_json::json;

use super::board;
use crate::domain::model::Stage;
use crate::error::{Error, Result};
use crate::jira::acli;
use crate::store::hub::HubStore;

const DEADLINE: Duration = Duration::from_secs(60);
pub const LABEL: &str = "loom-team";

#[derive(Clone, Debug, Default, Serialize)]
pub struct Synced {
    pub created: Vec<String>,
    pub moved: Vec<String>,
    pub failed: Vec<String>,
    /// When the sync's lease last ran to, after its latest renewal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lease_until: Option<crate::clock::Ts>,
}

/// The Jira status a rolled-up stage maps to.
pub fn status_for(stage: Stage) -> &'static str {
    match stage {
        Stage::Planned => "To Do",
        Stage::InProd => "Done",
        Stage::Cancelled => "Done",
        _ => "In Progress",
    }
}

/// Where cards are written: `acli` on the hub's host, or a test's stand-in.
pub trait Cards {
    fn create(&mut self, c: &acli::Create) -> std::result::Result<String, String>;
    fn transition(&mut self, key: &str, status: &str) -> std::result::Result<(), String>;
}

pub struct Acli;

impl Cards for Acli {
    fn create(&mut self, c: &acli::Create) -> std::result::Result<String, String> {
        acli::create(c, DEADLINE)
    }
    fn transition(&mut self, key: &str, status: &str) -> std::result::Result<(), String> {
        acli::transition(key, status, DEADLINE)
    }
}

/// One pass through `acli`.
pub fn sync(db: &dyn HubStore, project: &str, issue_type: &str, clock: &dyn crate::clock::Clock) -> Result<Synced> {
    // The live clock, so each renewal before a Jira call extends the lease from now (round 7).
    sync_clocked(db, project, issue_type, clock, &mut Acli)
}

/// One pass: a card for each outcome without one, and each card's status moved to its outcome's stage. It writes
/// only the card's columns (`set_jira`), so an assignment or a close made while it waits on Jira stands.
pub fn sync_with(
    db: &dyn HubStore,
    project: &str,
    issue_type: &str,
    now: crate::clock::Ts,
    cards: &mut dyn Cards,
) -> Result<Synced> {
    sync_clocked(db, project, issue_type, &Fixed(now), cards)
}

struct Fixed(crate::clock::Ts);

impl crate::clock::Clock for Fixed {
    fn now(&self) -> crate::clock::Ts {
        self.0
    }
}

/// `sync_with` reading the time from `clock`.
pub fn sync_clocked(
    db: &dyn HubStore,
    project: &str,
    issue_type: &str,
    clock: &dyn crate::clock::Clock,
    cards: &mut dyn Cards,
) -> Result<Synced> {
    let now = clock.now();
    if project.is_empty() || !project.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) {
        return Err(Error::usage("--project is a Jira project key, such as ENG"));
    }
    // One sync at a time across the hub (round 5): the server's loop and a `loom hub jira` run take turns.
    let holder = super::random(8)?;
    if !db.take_lease(LEASE, &holder, now.plus(LEASE_FOR), now)? {
        return Err(Error::refused("another Jira sync is running on this hub; it runs again on its next turn"));
    }
    let done = sync_held(db, project, issue_type, clock, &holder, cards);
    db.drop_lease(LEASE, &holder)?;
    done
}

/// Before each Jira call (round 6): the lease is renewed with fresh time, and a sync that lost it stops.
fn renew(db: &dyn HubStore, clock: &dyn crate::clock::Clock, holder: &str, out: &mut Synced) -> Result<()> {
    let until = clock.now().plus(LEASE_FOR);
    if db.renew_lease(LEASE, holder, until)? {
        out.lease_until = Some(until);
        return Ok(());
    }
    Err(Error::refused("this Jira sync lost its lease to another one; it stopped before writing more"))
}

const LEASE: &str = "jira";
/// A lease outlives a sync that died holding it by this long at most.
const LEASE_FOR: Duration = Duration::from_secs(30 * 60);

fn sync_held(
    db: &dyn HubStore,
    project: &str,
    issue_type: &str,
    clock: &dyn crate::clock::Clock,
    holder: &str,
    cards: &mut dyn Cards,
) -> Result<Synced> {
    let now = clock.now();
    let mut out = Synced::default();
    let b = board::board(db, now)?;
    for v in b.outcomes {
        // Read again right before acting: the board read may be minutes old by now (each Jira call can wait).
        let Some(mut o) = db.outcome(&v.outcome.id)? else { continue };
        if o.jira_key.is_none() {
            let text = format!("{} on the team board (written by loom). Status follows its items' facts.", o.id);
            let c = acli::Create {
                project: project.to_string(),
                issue_type: issue_type.to_string(),
                summary: format!("{} {}", o.id, o.title),
                description: json!({"type": "doc", "version": 1, "content": [
                    {"type": "paragraph", "content": [{"type": "text", "text": text}]}]}),
                labels: vec![LABEL.to_string()],
                assignee: None,
                parent: None,
                due: None,
            };
            renew(db, clock, holder, &mut out)?;
            match cards.create(&c) {
                Ok(key) => {
                    let status = status_for(Stage::Planned);
                    if db.set_jira(&o.id, &key, status)? {
                        o.jira_key = Some(key);
                        o.jira_status = Some(status.to_string());
                        out.created.push(o.id.clone());
                    } else {
                        // Another writer set the outcome's card meanwhile: that one is the outcome's; this card is
                        // left alone and named, never written to again.
                        out.failed.push(format!("{}: {key} was made while another card was set; close {key} in Jira", o.id));
                        let Some(fresh) = db.outcome(&o.id)? else { continue };
                        o = fresh;
                    }
                }
                Err(e) => {
                    out.failed.push(format!("{}: {e}", o.id));
                    continue;
                }
            }
        }
        let want = status_for(v.stage);
        if let Some(key) = o.jira_key.clone()
            && o.jira_status.as_deref() != Some(want)
        {
            renew(db, clock, holder, &mut out)?;
            match cards.transition(&key, want) {
                Ok(()) => {
                    if db.set_jira(&o.id, &key, want)? {
                        out.moved.push(format!("{} {want}", o.id));
                    }
                }
                Err(e) => out.failed.push(format!("{}: {e}", o.id)),
            }
        }
    }
    Ok(out)
}
