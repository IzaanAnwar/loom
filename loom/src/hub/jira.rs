//! The hub keeps Jira in sync once for the whole team (CER-561), instead of every laptop: a story for each card
//! that asked for one (CER-646: Jira is optional, a card may have none), its status moved from the rolled-up stage.
//! The hub card and its story name each other: a story the hub made carries the card's id and link, its feature or
//! modules and the laptop items under it in its description, kept current; a story linked by hand gets the same as a
//! comment whenever that text changes (the hub never rewrites a description it didn't write). It goes through the
//! Atlassian CLI (`acli`) as the laptop's sync does; the hub's host signs it in once.

use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};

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
    /// CER-646: cards whose cross-link text was written to their story (its description or a comment).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub linked: Vec<String>,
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
    /// CER-646: replaces the description of a story the hub made.
    fn describe(&mut self, _key: &str, _description: &Value) -> std::result::Result<(), String> {
        Ok(())
    }
    /// CER-646: a comment on a story linked by hand.
    fn comment(&mut self, _key: &str, _text: &str) -> std::result::Result<(), String> {
        Ok(())
    }
    /// The Jira site keys open on (`acme.atlassian.net`), when known.
    fn site(&mut self) -> Option<String> {
        None
    }
}

pub struct Acli;

impl Cards for Acli {
    fn create(&mut self, c: &acli::Create) -> std::result::Result<String, String> {
        acli::create(c, DEADLINE)
    }
    fn transition(&mut self, key: &str, status: &str) -> std::result::Result<(), String> {
        acli::transition(key, status, DEADLINE)
    }
    fn describe(&mut self, key: &str, description: &Value) -> std::result::Result<(), String> {
        acli::edit(&acli::Edit { key: key.into(), description: Some(description.clone()), ..Default::default() }, DEADLINE)
    }
    fn comment(&mut self, key: &str, text: &str) -> std::result::Result<(), String> {
        acli::add_comment(key, text, DEADLINE)
    }
    fn site(&mut self) -> Option<String> {
        acli::signed_in_site(DEADLINE).ok()
    }
}

/// CER-646: wakes the server's Jira loop now (a card asked for a story) instead of at its next 15-minute turn.
static WAKE: (std::sync::Mutex<bool>, std::sync::Condvar) = (std::sync::Mutex::new(false), std::sync::Condvar::new());

pub fn wake() {
    if let Ok(mut w) = WAKE.0.lock() {
        *w = true;
        WAKE.1.notify_all();
    }
}

/// Waits until `wake` or `max` passes.
pub fn sleep(max: Duration) {
    let Ok(w) = WAKE.0.lock() else { return std::thread::sleep(max) };
    if let Ok((mut w, _)) = WAKE.1.wait_timeout_while(w, max, |woken| !*woken) {
        *w = false;
    }
}

/// `hub_meta` key: where people reach the hub (`--public-url`), for the card link in a story.
pub const META_HUB_URL: &str = "hub.url";

/// The card's cross-link: its id and link, its feature or modules with their keys, and the laptop items under it.
pub fn note(db: &dyn HubStore, o: &crate::hub::model::Outcome, children: &[board::Child]) -> Result<String> {
    let url = db.meta(META_HUB_URL)?.filter(|u| !u.is_empty());
    let mut lines = vec![match url {
        Some(u) => format!("{} on the team board: {}/hub/#board/{}", o.id, u.trim_end_matches('/'), o.id),
        None => format!("{} on the team board.", o.id),
    }];
    let named = |id: &str| -> Result<String> {
        Ok(match db.outcome(id)?.and_then(|x| x.jira_key) {
            Some(k) => format!("{id} ({k})"),
            None => id.to_string(),
        })
    };
    let row = db.card(&o.id)?.unwrap_or_default();
    if let Some(p) = &row.parent_id {
        lines.push(format!("Module of {}.", named(p)?));
    }
    let modules: Vec<String> =
        db.cards()?.into_iter().filter(|c| c.parent_id.as_deref() == Some(o.id.as_str())).map(|c| c.id).collect();
    if !modules.is_empty() {
        lines.push(format!("Modules: {}.", modules.iter().map(|m| named(m)).collect::<Result<Vec<_>>>()?.join(", ")));
    }
    let mut items: Vec<String> = children.iter().map(|c| format!("{} ({})", c.work_id, c.person_id)).collect();
    items.sort();
    if !items.is_empty() {
        lines.push(format!("Laptop items: {}.", items.join(", ")));
    }
    lines.push("Written by loom: the status follows the card's facts.".into());
    Ok(lines.join("\n"))
}

fn adf(text: &str) -> Value {
    let paras: Vec<Value> = text
        .lines()
        .map(|l| json!({"type": "paragraph", "content": [{"type": "text", "text": l}]}))
        .collect();
    json!({"type": "doc", "version": 1, "content": paras})
}

fn hub_event(db: &dyn HubStore, id: &str, at: crate::clock::Ts, text: String) -> Result<()> {
    db.add_card_event(&crate::hub::model::CardEvent { card_id: id.into(), at, by: None, kind: "jira".into(), text })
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
    if db.meta(crate::hub::cards::META_JIRA_SITE)?.is_none() {
        renew(db, clock, holder, &mut out)?;
        if let Some(site) = cards.site() {
            db.set_meta(crate::hub::cards::META_JIRA_SITE, &site)?;
        }
    }
    let b = board::board(db, now)?;
    for v in b.outcomes {
        // Read again right before acting: the board read may be minutes old by now (each Jira call can wait).
        let Some(mut o) = db.outcome(&v.outcome.id)? else { continue };
        let row = db.card(&o.id)?.unwrap_or_default();
        let text = note(db, &o, &v.children)?;
        if o.jira_key.is_none() {
            // CER-646: only a card that asked for a story gets one.
            if !row.jira_want {
                continue;
            }
            let c = acli::Create {
                project: project.to_string(),
                issue_type: issue_type.to_string(),
                summary: format!("{} {}", o.id, o.title),
                description: adf(&text),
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
                        db.set_card_jira(&o.id, false, true, Some(&text))?;
                        hub_event(db, &o.id, clock.now(), format!("created the Jira story {key}"))?;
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
        let Some(key) = o.jira_key.clone() else { continue };
        // The cross-link, when its text changed: the description of a story the hub made, else a comment.
        let row = db.card(&o.id)?.unwrap_or_default();
        if row.jira_note.as_deref() != Some(text.as_str()) {
            renew(db, clock, holder, &mut out)?;
            let done = if row.jira_made { cards.describe(&key, &adf(&text)) } else { cards.comment(&key, &text) };
            match done {
                // Only while the key is still the one written to.
                Ok(()) if db.outcome(&o.id)?.and_then(|x| x.jira_key).as_deref() == Some(key.as_str()) => {
                    db.set_card_jira(&o.id, false, row.jira_made, Some(&text))?;
                    out.linked.push(o.id.clone());
                }
                Ok(()) => {}
                Err(e) => out.failed.push(format!("{}: {e}", o.id)),
            }
        }
        let want = status_for(v.stage);
        if o.jira_status.as_deref() != Some(want) {
            renew(db, clock, holder, &mut out)?;
            match cards.transition(&key, want) {
                Ok(()) => {
                    if db.set_jira(&o.id, &key, want)? {
                        hub_event(db, &o.id, clock.now(), format!("moved the Jira story {key} to {want}"))?;
                        out.moved.push(format!("{} {want}", o.id));
                    }
                }
                Err(e) => out.failed.push(format!("{}: {e}", o.id)),
            }
        }
    }
    Ok(out)
}
