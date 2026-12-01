//! The hub keeps Jira in sync once for the whole team (CER-561), instead of every laptop: a story for each card
//! that asked for one (CER-646: Jira is optional, a card may have none), its status moved from the rolled-up stage.
//! The hub card and its story name each other. The hub's side of that lives in one fenced section of the story's
//! description (`-- loom hub --` to `-- end loom hub --`): the card's id and link, its feature and its modules with
//! their keys. The hub replaces only that section, on stories it made and stories linked by hand alike, and leaves
//! everything people wrote untouched; it never comments. It writes only when that text changes, which is rare (a
//! key linked, a module split off, a module's story made), and a hub upgraded to this records the text each story
//! would have without writing it. After a Jira failure a card waits (15 minutes, doubling to a day) before its next
//! try. It goes through the Atlassian CLI (`acli`) as the laptop's sync does; the hub's host signs it in once.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};

use super::board;
use crate::domain::model::Stage;
use crate::error::{Error, Result};
use crate::jira::{acli, adf};
use crate::store::hub::{HubStore, META_JIRA_SEED};

const DEADLINE: Duration = Duration::from_secs(60);
pub const LABEL: &str = "loom-team";
/// The markers around the hub's section of a story's description.
pub const START: &str = "-- loom hub --";
pub const END: &str = "-- end loom hub --";
/// A card's first wait after a Jira failure; each failure in a row doubles it, up to `RETRY_MAX`.
const RETRY_FIRST: Duration = Duration::from_secs(15 * 60);
const RETRY_MAX: Duration = Duration::from_secs(24 * 3600);

#[derive(Clone, Debug, Default, Serialize)]
pub struct Synced {
    pub created: Vec<String>,
    /// CER-646: cards whose section in their story's description was written.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub linked: Vec<String>,
    pub moved: Vec<String>,
    pub failed: Vec<String>,
    /// CER-646: cards left for a later pass after Jira failed for them (each waits longer after each failure).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub later: Vec<String>,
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
    /// CER-646: the story's description as Jira holds it (ADF), None when it has none.
    fn description(&mut self, _key: &str) -> std::result::Result<Option<Value>, String> {
        Ok(None)
    }
    /// CER-646: replaces the story's description (the sync sends it back with only its own section changed).
    fn describe(&mut self, _key: &str, _description: &Value) -> std::result::Result<(), String> {
        Ok(())
    }
    /// CER-646: the story an earlier create made for `card` though its answer never came (a timeout), if any.
    fn find(&mut self, _project: &str, _card: &str) -> std::result::Result<Option<String>, String> {
        Ok(None)
    }
    /// The Jira site keys open on (`acme.atlassian.net`), when known.
    fn site(&mut self) -> Option<String> {
        None
    }
}

pub struct Acli;

/// A key or card id safe inside JQL: letters, digits and dashes.
fn plain_id(s: &str) -> std::result::Result<&str, String> {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        Ok(s)
    } else {
        Err(format!("{s:?} is no Jira key"))
    }
}

impl Cards for Acli {
    fn create(&mut self, c: &acli::Create) -> std::result::Result<String, String> {
        acli::create(c, DEADLINE)
    }
    fn transition(&mut self, key: &str, status: &str) -> std::result::Result<(), String> {
        acli::transition(key, status, DEADLINE)
    }
    fn description(&mut self, key: &str) -> std::result::Result<Option<Value>, String> {
        let found = acli::search(&format!("key = {}", plain_id(key)?), "key,description", DEADLINE)?;
        Ok(found.into_iter().find(|i| i.key == key).and_then(|i| i.fields.description))
    }
    fn describe(&mut self, key: &str, description: &Value) -> std::result::Result<(), String> {
        acli::edit(&acli::Edit { key: key.into(), description: Some(description.clone()), ..Default::default() }, DEADLINE)
    }
    fn find(&mut self, project: &str, card: &str) -> std::result::Result<Option<String>, String> {
        let jql = format!(
            "project = {} AND labels = \"{LABEL}\" AND summary ~ \"\\\"{}\\\"\" ORDER BY key ASC",
            plain_id(project)?,
            plain_id(card)?
        );
        let prefix = format!("{card} ");
        Ok(acli::search(&jql, "key,summary", DEADLINE)?.into_iter().find(|i| i.fields.summary.starts_with(&prefix)).map(|i| i.key))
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

/// What one pass knows of every card, read once: each module's feature, each feature's modules, and the keys.
pub struct Notes {
    url: Option<String>,
    parent: BTreeMap<String, String>,
    modules: BTreeMap<String, Vec<String>>,
    keys: BTreeMap<String, Option<String>>,
}

impl Notes {
    pub fn read(db: &dyn HubStore, outcomes: &[board::OutcomeView]) -> Result<Notes> {
        let mut parent = BTreeMap::new();
        let mut modules: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for c in db.cards()? {
            if let Some(p) = c.parent_id {
                modules.entry(p.clone()).or_default().push(c.id.clone());
                parent.insert(c.id, p);
            }
        }
        let keys = outcomes.iter().map(|v| (v.outcome.id.clone(), v.outcome.jira_key.clone())).collect();
        Ok(Notes { url: db.meta(META_HUB_URL)?.filter(|u| !u.is_empty()), parent, modules, keys })
    }

    fn key(&mut self, db: &dyn HubStore, id: &str) -> Result<Option<String>> {
        if let Some(k) = self.keys.get(id) {
            return Ok(k.clone());
        }
        let k = db.outcome(id)?.and_then(|o| o.jira_key);
        self.keys.insert(id.to_string(), k.clone());
        Ok(k)
    }

    /// The card's cross-link: its id and link, its feature or its modules with their keys. Only parts that change
    /// rarely, so a story is written rarely (the laptop items under a card are on the card, not in Jira).
    pub fn note(&mut self, db: &dyn HubStore, id: &str) -> Result<String> {
        let mut lines = vec![match &self.url {
            Some(u) => format!("{id} on the team board: {}/hub/#board/{id}", u.trim_end_matches('/')),
            None => format!("{id} on the team board."),
        }];
        let (parent, mods) = (self.parent.get(id).cloned(), self.modules.get(id).cloned());
        let mut named = |n: &str| -> Result<String> {
            Ok(match self.key(db, n)? {
                Some(k) => format!("{n} ({k})"),
                None => n.to_string(),
            })
        };
        if let Some(p) = parent {
            lines.push(format!("Module of {}.", named(&p)?));
        }
        if let Some(mods) = mods {
            let named: Vec<String> = mods.iter().map(|m| named(m)).collect::<Result<_>>()?;
            lines.push(format!("Modules: {}.", named.join(", ")));
        }
        lines.push("The team hub keeps only the lines between these markers; the rest of this description is yours.".into());
        Ok(lines.join("\n"))
    }
}

fn paragraph(text: &str) -> Value {
    json!({"type": "paragraph", "content": [{"type": "text", "text": text}]})
}

fn is_marker(node: &Value, marker: &str) -> bool {
    node.get("type").and_then(Value::as_str) == Some("paragraph") && adf::text_of(node).trim() == marker
}

/// Where the hub's section sits among the description's top-level nodes: its markers, inclusive.
fn span(nodes: &[Value]) -> Option<(usize, usize)> {
    let s = nodes.iter().position(|n| is_marker(n, START))?;
    let e = nodes[s..].iter().position(|n| is_marker(n, END))? + s;
    Some((s, e))
}

/// The text between the hub's markers as Jira holds it, one line per paragraph; None when there is no section.
pub fn section(desc: Option<&Value>) -> Option<String> {
    let nodes = adf::top(desc);
    let (s, e) = span(&nodes)?;
    Some(nodes[s + 1..e].iter().map(adf::text_of).collect::<Vec<_>>().join("\n"))
}

/// The description with the hub's section set to `note`: replaced where it is, else added at the end. Every other
/// node stays as Jira holds it.
pub fn with_section(desc: Option<&Value>, note: &str) -> Value {
    let mut nodes = adf::top(desc);
    let mut fenced = vec![paragraph(START)];
    fenced.extend(note.lines().map(adf::linked_paragraph));
    fenced.push(paragraph(END));
    match span(&nodes) {
        Some((s, e)) => {
            nodes.splice(s..=e, fenced);
        }
        None => nodes.extend(fenced),
    }
    json!({"type": "doc", "version": 1, "content": nodes})
}

/// How long a card waits after its `tries`-th Jira failure in a row.
pub fn retry_after(tries: i64) -> Duration {
    let doubled = RETRY_FIRST.saturating_mul(1u32 << tries.saturating_sub(1).clamp(0, 16) as u32);
    doubled.min(RETRY_MAX)
}

fn hub_event(db: &dyn HubStore, id: &str, at: crate::clock::Ts, text: String) -> Result<()> {
    db.add_card_event(&crate::hub::model::CardEvent { card_id: id.into(), at, by: None, kind: "jira".into(), text })
}

/// One pass through `acli`.
pub fn sync(db: &dyn HubStore, project: &str, issue_type: &str, clock: &dyn crate::clock::Clock) -> Result<Synced> {
    // The live clock, so each renewal before a Jira call extends the lease from now (round 7).
    sync_clocked(db, project, issue_type, clock, &mut Acli)
}

/// One pass: a story for each card that asked for one, each story's hub section kept current, and its status moved
/// to the card's stage. It writes only the card's own columns (`set_jira`, `jira_written`), so an assignment, a close
/// or an ask taken back while it waits on Jira stands.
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

/// Why a card's pass stopped: Jira failed for it (it backs off), or the hub itself did (the whole pass stops).
enum Stop {
    Jira(String),
    Hub(Error),
}

impl From<Error> for Stop {
    fn from(e: Error) -> Stop {
        Stop::Hub(e)
    }
}

struct Pass<'a> {
    db: &'a dyn HubStore,
    clock: &'a dyn crate::clock::Clock,
    holder: &'a str,
    project: &'a str,
    issue_type: &'a str,
    cards: &'a mut dyn Cards,
    out: Synced,
}

impl Pass<'_> {
    fn renew(&mut self) -> Result<()> {
        renew(self.db, self.clock, self.holder, &mut self.out)
    }

    /// One card: its story made if asked for and missing, its hub section written if its text changed, its status
    /// moved if its stage did.
    fn card(&mut self, mut o: crate::hub::model::Outcome, stage: Stage, text: &str, notes: &mut Notes) -> std::result::Result<(), Stop> {
        let db = self.db;
        let mut written = db.card(&o.id)?.unwrap_or_default().jira_note;
        if o.jira_key.is_none() {
            self.renew()?;
            // Read right before acting: an ask taken back while this pass waited on Jira for other cards stands.
            let row = db.card(&o.id)?.unwrap_or_default();
            if !row.jira_want {
                return Ok(());
            }
            // After a failed try, a create whose answer never came (a timeout) may have made the story: look first.
            let found = if row.jira_tries > 0 { self.cards.find(self.project, &o.id).map_err(Stop::Jira)? } else { None };
            let key = match &found {
                Some(k) => k.clone(),
                None => {
                    let c = acli::Create {
                        project: self.project.to_string(),
                        issue_type: self.issue_type.to_string(),
                        summary: format!("{} {}", o.id, o.title),
                        description: with_section(None, text),
                        labels: vec![LABEL.to_string()],
                        assignee: None,
                        parent: None,
                        due: None,
                    };
                    self.renew()?;
                    self.cards.create(&c).map_err(Stop::Jira)?
                }
            };
            // The ask was taken back while Jira made the story: the card stays without one, and the story is named.
            if found.is_none() && !db.card(&o.id)?.unwrap_or_default().jira_want {
                self.out.failed.push(format!("{}: {key} was made after the ask was taken back; close {key} in Jira", o.id));
                return Ok(());
            }
            let status = status_for(Stage::Planned);
            if db.set_jira(&o.id, &key, status)? {
                // A found story's section is checked below, as Jira holds it.
                written = found.is_none().then(|| text.to_string());
                db.jira_written(&o.id, written.as_deref().unwrap_or(""), true)?;
                hub_event(db, &o.id, self.clock.now(), format!("created the Jira story {key}"))?;
                notes.keys.insert(o.id.clone(), Some(key.clone()));
                o.jira_key = Some(key);
                o.jira_status = Some(status.to_string());
                self.out.created.push(o.id.clone());
            } else {
                // Another writer set the outcome's card meanwhile: that one is the outcome's; this story is left
                // alone and named, never written to again.
                self.out.failed.push(format!("{}: {key} was made while another card was set; close {key} in Jira", o.id));
                let Some(fresh) = db.outcome(&o.id)? else { return Ok(()) };
                o = fresh;
                written = db.card(&o.id)?.unwrap_or_default().jira_note;
            }
        }
        let Some(key) = o.jira_key.clone() else { return Ok(()) };
        if written.as_deref() != Some(text) {
            // Read the story first: only the hub's section changes, and a write that may have saved before a
            // timeout is not made twice.
            self.renew()?;
            let desc = self.cards.description(&key).map_err(Stop::Jira)?;
            let wrote = section(desc.as_ref()).as_deref() != Some(text);
            if wrote {
                self.renew()?;
                self.cards.describe(&key, &with_section(desc.as_ref(), text)).map_err(Stop::Jira)?;
            }
            // Only while the key is still the one written to.
            if db.outcome(&o.id)?.and_then(|x| x.jira_key).as_deref() == Some(key.as_str()) {
                db.jira_written(&o.id, text, false)?;
                if wrote {
                    self.out.linked.push(o.id.clone());
                }
            }
        }
        let want = status_for(stage);
        if o.jira_status.as_deref() != Some(want) {
            self.renew()?;
            self.cards.transition(&key, want).map_err(Stop::Jira)?;
            if db.set_jira(&o.id, &key, want)? {
                hub_event(db, &o.id, self.clock.now(), format!("moved the Jira story {key} to {want}"))?;
                self.out.moved.push(format!("{} {want}", o.id));
            }
        }
        Ok(())
    }
}

fn sync_held(
    db: &dyn HubStore,
    project: &str,
    issue_type: &str,
    clock: &dyn crate::clock::Clock,
    holder: &str,
    cards: &mut dyn Cards,
) -> Result<Synced> {
    let now = clock.now();
    let mut p = Pass { db, clock, holder, project, issue_type, cards, out: Synced::default() };
    // The site keys open on, every pass: the host may have signed `acli` in to another site since.
    p.renew()?;
    if let Some(site) = p.cards.site().filter(|s| !s.is_empty())
        && db.meta(crate::hub::cards::META_JIRA_SITE)?.as_deref() != Some(site.as_str())
    {
        db.set_meta(crate::hub::cards::META_JIRA_SITE, &site)?;
    }
    // An upgraded hub's first pass records each linked story's text as written, so the upgrade edits no story.
    let seed = db.meta(META_JIRA_SEED)?.as_deref() == Some("1");
    let b = board::board(db, now)?;
    let mut notes = Notes::read(db, &b.outcomes)?;
    for v in b.outcomes {
        // Read again right before acting: the board read may be minutes old by now (each Jira call can wait).
        let Some(o) = db.outcome(&v.outcome.id)? else { continue };
        let row = db.card(&o.id)?.unwrap_or_default();
        // Notes only for cards that have a story or want one.
        if o.jira_key.is_none() && !row.jira_want {
            continue;
        }
        let text = notes.note(db, &o.id)?;
        if seed && o.jira_key.is_some() && row.jira_note.is_none() {
            db.jira_written(&o.id, &text, false)?;
        }
        if row.jira_retry_at.is_some_and(|t| t > clock.now()) {
            p.out.later.push(o.id.clone());
            continue;
        }
        match p.card(o.clone(), v.stage, &text, &mut notes) {
            Ok(()) if row.jira_tries > 0 => db.set_jira_retry(&o.id, 0, None)?,
            Ok(()) => {}
            Err(Stop::Jira(e)) => {
                let tries = row.jira_tries + 1;
                db.set_jira_retry(&o.id, tries, Some(clock.now().plus(retry_after(tries))))?;
                p.out.failed.push(format!("{}: {e}", o.id));
            }
            Err(Stop::Hub(e)) => return Err(e),
        }
    }
    if seed {
        db.set_meta(META_JIRA_SEED, "")?;
    }
    Ok(p.out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hub_section_replaces_only_itself() {
        let people = json!({"type": "doc", "version": 1, "content": [
            {"type": "paragraph", "content": [{"type": "text", "text": "Why: renewals slip."}]},
            {"type": "bulletList", "content": [{"type": "listItem", "content": [
                {"type": "paragraph", "content": [{"type": "text", "text": "a person's list"}]}]}]}]});
        let first = with_section(Some(&people), "TEAM-1 on the team board.\nModules: TEAM-2.");
        assert_eq!(section(Some(&first)).as_deref(), Some("TEAM-1 on the team board.\nModules: TEAM-2."));
        assert_eq!(first["content"][0], people["content"][0], "people's words come first, untouched");
        assert_eq!(first["content"][1], people["content"][1]);
        // A person adds a line after the section; the hub's next write keeps it.
        let mut edited = first.clone();
        edited["content"].as_array_mut().unwrap().push(json!({"type": "paragraph", "content": [{"type": "text", "text": "PS"}]}));
        let second = with_section(Some(&edited), "TEAM-1 on the team board.\nModules: TEAM-2 (ACME-9).");
        let n = second["content"].as_array().unwrap();
        assert_eq!(n.len(), edited["content"].as_array().unwrap().len(), "one section, replaced in place");
        assert_eq!(n.last().unwrap(), edited["content"].as_array().unwrap().last().unwrap());
        assert_eq!(section(Some(&second)).as_deref(), Some("TEAM-1 on the team board.\nModules: TEAM-2 (ACME-9)."));
        assert_eq!(section(None), None);
        assert_eq!(section(Some(&people)), None);
    }

    #[test]
    fn a_failing_card_waits_longer_each_time_up_to_a_day() {
        let mins = |n| retry_after(n).as_secs() / 60;
        assert_eq!((mins(1), mins(2), mins(3)), (15, 30, 60));
        assert_eq!(mins(8), 24 * 60);
        assert_eq!(mins(40), 24 * 60);
    }
}
