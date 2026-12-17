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

/// Jira can take over a minute to answer (CER-752); the hub has no timeout setting of its own.
const DEADLINE: Duration = acli::MIN_DEADLINE;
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
    /// Cards whose key is in a Jira project the hub doesn't write to: left alone.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<String>,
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
    /// CER-646: the story's description as Jira holds it (ADF), None when it has none. A story Jira no longer
    /// has under this key (moved or deleted) is an error, so its new self is never written over.
    fn description(&mut self, _key: &str) -> std::result::Result<Option<Value>, String> {
        Ok(None)
    }
    /// The story's status as Jira writes it, when known: a move whose answer never came may have saved.
    fn summary(&mut self, _key: &str) -> std::result::Result<Option<String>, String> {
        Ok(None)
    }
    fn rename(&mut self, _key: &str, _title: &str) -> std::result::Result<(), String> {
        Ok(())
    }
    fn status(&mut self, _key: &str) -> std::result::Result<Option<String>, String> {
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

/// The story under exactly this key. Jira answers a moved story's old key with its new one: that is not this story.
fn issue(key: &str, fields: &str) -> std::result::Result<acli::Issue, String> {
    let found = acli::search(&format!("key = {}", plain_id(key)?), fields, DEADLINE)?;
    found.into_iter().find(|i| i.key == key).ok_or_else(|| missing(key))
}

/// Why a story isn't written: Jira has no story under its key any more.
pub fn missing(key: &str) -> String {
    format!("{key} not found in Jira (moved or deleted?); link its new key")
}

impl Cards for Acli {
    fn create(&mut self, c: &acli::Create) -> std::result::Result<String, String> {
        acli::create(c, DEADLINE)
    }
    fn transition(&mut self, key: &str, status: &str) -> std::result::Result<(), String> {
        acli::transition(key, status, DEADLINE)
    }
    fn description(&mut self, key: &str) -> std::result::Result<Option<Value>, String> {
        Ok(issue(key, "key,description")?.fields.description)
    }
    fn summary(&mut self, key: &str) -> std::result::Result<Option<String>, String> {
        Ok(Some(issue(key, "key,summary")?.fields.summary))
    }
    fn rename(&mut self, key: &str, title: &str) -> std::result::Result<(), String> {
        acli::edit(&acli::Edit { key: key.into(), summary: Some(title.into()), ..Default::default() }, DEADLINE)
    }
    fn status(&mut self, key: &str) -> std::result::Result<Option<String>, String> {
        Ok(issue(key, "key,status")?.fields.status.map(|s| s.name))
    }
    fn describe(&mut self, key: &str, description: &Value) -> std::result::Result<(), String> {
        acli::edit(&acli::Edit { key: key.into(), description: Some(description.clone()), ..Default::default() }, DEADLINE)
    }
    fn find(&mut self, project: &str, card: &str) -> std::result::Result<Option<String>, String> {
        let jql = format!(
            "project = {} AND labels = \"{LABEL}\" AND summary ~ \"\\\"{}\\\"\" ORDER BY key ASC",
            plain_id(project)?,
            if card.parse::<crate::contract::SharedId>().is_ok() { card } else { plain_id(card)? }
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
    shared: BTreeMap<String, crate::contract::SharedId>,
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
        let url = db.meta(META_HUB_URL)?.filter(|u| !u.is_empty());
        Ok(Notes { url, shared: db.shared_ids()?, parent, modules, keys })
    }

    fn key(&mut self, db: &dyn HubStore, id: &str) -> Result<Option<String>> {
        if let Some(k) = self.keys.get(id) {
            return Ok(k.clone());
        }
        let k = db.outcome(id)?.and_then(|o| o.jira_key);
        self.keys.insert(id.to_string(), k.clone());
        Ok(k)
    }

    /// The card's cross-link: its id and a link that opens its shared item in the desktop app, its feature or its
    /// modules with their keys. Jira makes only web addresses clickable, so with a public URL the link goes through
    /// the hub (`/hub/open/<id>` sends the browser on to `loom://item/<id>`); without one it is the app link as text.
    /// Only parts that change rarely, so a story is written rarely (the laptop items under a card are on the card,
    /// not in Jira).
    pub fn note(&mut self, db: &dyn HubStore, id: &str) -> Result<String> {
        let mut lines = vec![match (self.shared.get(id), &self.url) {
            (Some(shared), Some(url)) => format!("{id} on the shared board: {}/hub/open/{shared}", url.trim_end_matches('/')),
            (Some(shared), None) => format!("{id} on the shared board: loom://item/{shared}"),
            (None, _) => format!("{id} on the shared board."),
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

/// Where the hub's section sits among the description's top-level nodes: its markers, inclusive. Each end marker
/// pairs with the last start marker before it; the first such pair is the section. A start whose end a person
/// deleted pairs with nothing, so the words typed after it are never taken for the hub's.
fn span(nodes: &[Value]) -> Option<(usize, usize)> {
    let mut start = None;
    for (i, n) in nodes.iter().enumerate() {
        if is_marker(n, START) {
            start = Some(i);
        } else if is_marker(n, END)
            && let Some(s) = start
        {
            return Some((s, i));
        }
    }
    None
}

/// The cross-link older hubs wrote without markers: the one line the first team hub put in each story it made
/// (`TEAM-1 on the team board (written by loom). ...`), dropped when the fenced section first goes in.
fn is_old_note(node: &Value) -> bool {
    node.get("type").and_then(Value::as_str) == Some("paragraph")
        && adf::text_of(node).trim().ends_with("on the team board (written by loom). Status follows its items' facts.")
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
        None => {
            nodes.retain(|n| !is_old_note(n));
            nodes.extend(fenced);
        }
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
    /// Description writes left this pass for cards whose text changed only in its link (a new `--public-url`).
    url_writes: usize,
}

/// At most this many stories are rewritten per pass when only the hub's link changed, so a new public URL
/// spreads its writes over passes instead of rewriting every story at once.
const URL_WRITES_PER_PASS: usize = 10;

/// Whether `old` and `new` differ only in their first line (the card's link).
fn only_link_changed(old: &str, new: &str) -> bool {
    let (o, n) = (old.split_once('\n'), new.split_once('\n'));
    matches!((o, n), (Some((a, x)), Some((b, y))) if a != b && x == y)
}

/// Whether the note's first line carries a link to the card: a story is never rewritten only to lose its link.
fn links(note: &str) -> bool {
    note.lines().next().is_some_and(|line| line.contains("://"))
}

impl Pass<'_> {
    fn renew(&mut self) -> Result<()> {
        renew(self.db, self.clock, self.holder, &mut self.out)
    }

    /// A card that asked for a story and has none: the story a lost or unrecorded create made is found first (a
    /// timeout, a crash before the key was kept, an ask taken back and asked again), else one is made.
    fn create(&mut self, id: &str, title: &str, text: &str, notes: &mut Notes) -> std::result::Result<(), Stop> {
        let db = self.db;
        self.renew()?;
        // Read right before acting: an ask taken back while this pass waited on Jira for other cards stands.
        if !db.card(id)?.unwrap_or_default().jira_want {
            return Ok(());
        }
        let found = self.cards.find(self.project, id).map_err(Stop::Jira)?;
        let key = match &found {
            Some(k) => k.clone(),
            None => {
                let c = acli::Create {
                    project: self.project.to_string(),
                    issue_type: self.issue_type.to_string(),
                    summary: format!("{id} {title}"),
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
        // Asked again, the next pass finds this story instead of making another.
        if !db.card(id)?.unwrap_or_default().jira_want {
            self.out.failed.push(format!("{id}: {key} was made after the ask was taken back; close {key} in Jira or ask again"));
            return Ok(());
        }
        // A found story may have moved in Jira since it was made: no status is kept for it, so the write step reads
        // Jira's and moves it to the card's.
        let status = if found.is_none() { status_for(Stage::Planned) } else { "" };
        if db.set_jira(id, &key, status)? {
            // A found story's section is checked by the write step, as Jira holds it.
            db.jira_written(id, if found.is_none() { text } else { "" }, true)?;
            let verb = if found.is_none() { "created" } else { "found" };
            hub_event(db, id, self.clock.now(), format!("{verb} Jira story {key}"))?;
            notes.keys.insert(id.to_string(), Some(key));
            self.out.created.push(id.to_string());
        } else {
            // Another writer set the outcome's card meanwhile: that one is the outcome's; this story is left alone
            // and named, never written to again.
            self.out.failed.push(format!("{id}: {key} was made while another card was set; close {key} in Jira"));
        }
        Ok(())
    }

    /// A card with a story: its hub section written if its text changed, its status moved if its stage did.
    fn write(&mut self, o: &crate::hub::model::Outcome, stage: Stage, text: &str) -> std::result::Result<(), Stop> {
        let db = self.db;
        let Some(key) = o.jira_key.clone() else { return Ok(()) };
        let written = db.card(&o.id)?.unwrap_or_default().jira_note;
        let link_only = written.as_deref().is_some_and(|w| only_link_changed(w, text));
        // Only the card's link changed: never to no link at all, and a few stories per pass.
        let paced = link_only && (!links(text) || self.url_writes == 0);
        if written.as_deref() != Some(text) && !paced {
            if link_only {
                self.url_writes -= 1;
            }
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
        if o.id.parse::<crate::contract::SharedId>().is_ok() {
            return self.sync_shared_fields(o, &key, want);
        }
        if o.jira_status.as_deref() != Some(want) {
            // A move whose answer never came may have saved: Jira's own status first.
            self.renew()?;
            let now = self.cards.status(&key).map_err(Stop::Jira)?;
            let moving = now.as_deref() != Some(want);
            if moving {
                self.renew()?;
                self.cards.transition(&key, want).map_err(Stop::Jira)?;
            }
            if db.set_jira_status(&o.id, &key, want)? {
                let text = if moving {
                    format!("moved Jira story {key} to {want}")
                } else {
                    format!("noted Jira story {key} was already {want}")
                };
                hub_event(db, &o.id, self.clock.now(), text)?;
                if moving {
                    self.out.moved.push(format!("{} {want}", o.id));
                }
            }
        }
        Ok(())
    }

    fn sync_shared_fields(&mut self, o: &crate::hub::model::Outcome, key: &str, desired: &str) -> std::result::Result<(), Stop> {
        let db = self.db;
        let baseline = format!("desktop.jira.{}.{}", o.id, key);
        let title_prefix = format!("{} ", o.id);
        let title_was = db.meta(&format!("{baseline}.title"))?;
        self.renew()?;
        if let Some(summary) = self.cards.summary(key).map_err(Stop::Jira)? {
            let jira = summary.strip_prefix(&title_prefix).unwrap_or(&summary).trim();
            if !jira.is_empty() {
                match reconcile(title_was.as_deref(), &o.title, jira) {
                    Direction::In => {
                        if crate::domain::mask::credential_in(jira).is_none()
                            && !jira.chars().any(char::is_control)
                            && db.retitle_from_jira(&o.id, key, &o.title, jira)?
                        {
                            db.set_meta(&format!("{baseline}.title"), jira)?;
                        }
                    }
                    Direction::Out => {
                        self.renew()?;
                        self.cards.rename(key, &format!("{title_prefix}{}", o.title)).map_err(Stop::Jira)?;
                        db.set_meta(&format!("{baseline}.title"), &o.title)?;
                    }
                    Direction::Same => db.set_meta(&format!("{baseline}.title"), &o.title)?,
                    Direction::Conflict => self.out.failed.push(format!("{} and {key} both changed title", o.id)),
                }
            }
        }
        let stage_was = db.meta(&format!("{baseline}.stage"))?;
        self.renew()?;
        if let Some(remote) = self.cards.status(key).map_err(Stop::Jira)? {
            // With no baseline the hub's stage wins, as its title does: the status a new story was created with is
            // no edit in Jira.
            let local_changed = stage_was.as_deref().is_none_or(|prior| prior != desired);
            let moved_in_jira = stage_was.is_some()
                && o.jira_status.as_deref().is_some_and(|prior| !prior.is_empty() && prior != remote);
            if local_changed && moved_in_jira && remote != desired {
                self.out.failed.push(format!("{} and {key} both changed status", o.id));
            } else {
                let status = if local_changed && remote != desired {
                    self.renew()?;
                    self.cards.transition(key, desired).map_err(Stop::Jira)?;
                    self.out.moved.push(format!("{} {desired}", o.id));
                    desired
                } else {
                    &remote
                };
                if db.set_jira_status(&o.id, key, status)? {
                    db.set_meta(&format!("{baseline}.stage"), desired)?;
                }
            }
        }
        Ok(())
    }

    /// A card's try done: a Jira failure makes it wait longer each time, a success clears its waiting.
    fn settle(&mut self, id: &str, tries: i64, done: std::result::Result<(), Stop>) -> Result<()> {
        match done {
            Ok(()) if tries > 0 => self.db.set_jira_retry(id, 0, None),
            Ok(()) => Ok(()),
            Err(Stop::Jira(e)) => {
                let tries = tries + 1;
                self.db.set_jira_retry(id, tries, Some(self.clock.now().plus(retry_after(tries))))?;
                self.out.failed.push(format!("{id}: {e}"));
                Ok(())
            }
            Err(Stop::Hub(e)) => Err(e),
        }
    }
}

#[derive(Debug, PartialEq)]
enum Direction { In, Out, Same, Conflict }

/// Which side's title moves. With no baseline (the first sync) the hub's title wins and Jira is updated.
fn reconcile(baseline: Option<&str>, local: &str, remote: &str) -> Direction {
    if local == remote {
        return Direction::Same;
    }
    match baseline {
        None => Direction::Out,
        Some(previous) if previous == local => Direction::In,
        Some(previous) if previous == remote => Direction::Out,
        Some(_) => Direction::Conflict,
    }
}

/// The Jira projects the sync writes to: its own and the ones the hub links by hand.
fn writable(db: &dyn HubStore, project: &str) -> Result<Vec<String>> {
    let mut all = crate::hub::cards::linked_projects(db)?;
    if !all.iter().any(|p| p == project) {
        all.push(project.to_string());
    }
    Ok(all)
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
    let mut p = Pass { db, clock, holder, project, issue_type, cards, out: Synced::default(), url_writes: URL_WRITES_PER_PASS };
    // The site keys open on, every pass: the host may have signed `acli` in to another site since.
    p.renew()?;
    if let Some(site) = p.cards.site().filter(|s| !s.is_empty())
        && db.meta(crate::hub::cards::META_JIRA_SITE)?.as_deref() != Some(site.as_str())
    {
        db.set_meta(crate::hub::cards::META_JIRA_SITE, &site)?;
    }
    // An upgraded hub's first pass records each linked story's text as written, so the upgrade edits no story.
    let seed = db.meta(META_JIRA_SEED)?.as_deref() == Some("1");
    let projects = writable(db, project)?;
    let b = board::board(db, now)?;
    let mut notes = Notes::read(db, &b.outcomes)?;
    // Stories first, features before their modules, so a split's feature names its modules' keys in one write.
    let mut asks: Vec<&board::OutcomeView> = b.outcomes.iter().filter(|v| v.outcome.jira_key.is_none()).collect();
    asks.sort_by_key(|v| notes.parent.contains_key(&v.outcome.id));
    for v in asks {
        // Read again right before acting: the board read may be minutes old by now (each Jira call can wait).
        let Some(o) = db.outcome(&v.outcome.id)? else { continue };
        let row = db.card(&o.id)?.unwrap_or_default();
        if o.jira_key.is_some() || !row.jira_want {
            continue;
        }
        if row.jira_retry_at.is_some_and(|t| t > clock.now()) {
            p.out.later.push(o.id.clone());
            continue;
        }
        let text = notes.note(db, &o.id)?;
        let done = p.create(&o.id, &o.title, &text, &mut notes);
        p.settle(&o.id, row.jira_tries, done)?;
    }
    let shared = db.jira_shared()?;
    for v in &b.outcomes {
        let Some(o) = db.outcome(&v.outcome.id)? else { continue };
        let Some(key) = o.jira_key.as_deref() else { continue };
        // A key in a project the hub doesn't write to (linked before the host narrowed its projects) is left alone.
        if !projects.iter().any(|p| Some(p.as_str()) == key.split_once('-').map(|(p, _)| p)) {
            p.out.skipped.push(format!("{}: {key}", o.id));
            continue;
        }
        // Cards linked to one story before the hub kept one card per story: each would take the other's title as a
        // Jira edit, so neither is synced until a person unlinks one.
        if let Some(cards) = shared.get(key) {
            let others: Vec<&str> = cards.iter().map(String::as_str).filter(|c| *c != o.id).collect();
            p.out.skipped.push(format!("{}: {key} is linked to {} as well; unlink all but one", o.id, others.join(", ")));
            continue;
        }
        let row = db.card(&o.id)?.unwrap_or_default();
        let text = notes.note(db, &o.id)?;
        // Stories this pass made or found are written by it, not seeded.
        if seed && row.jira_note.as_deref() != Some(text.as_str()) && !p.out.created.contains(&o.id) {
            db.jira_written(&o.id, &text, false)?;
        }
        if row.jira_retry_at.is_some_and(|t| t > clock.now()) {
            if !p.out.later.contains(&o.id) {
                p.out.later.push(o.id.clone());
            }
            continue;
        }
        let stage = if o.id.parse::<crate::contract::SharedId>().is_ok() {
            db.shared_stage(&o.id)?.unwrap_or(v.stage)
        } else {
            v.stage
        };
        let done = p.write(&o, stage, &text);
        p.settle(&o.id, db.card(&o.id)?.unwrap_or_default().jira_tries, done)?;
    }
    if seed {
        db.set_meta(META_JIRA_SEED, "")?;
    }
    Ok(p.out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hub's Jira calls keep the longer Jira deadline, not `gh`'s minute.
    #[test]
    fn hub_jira_calls_get_the_jira_deadline() {
        assert_eq!(DEADLINE, acli::MIN_DEADLINE);
        assert!(DEADLINE > Duration::from_secs(90), "an 80-second answer is not cut off");
    }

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

    fn para(t: &str) -> Value {
        paragraph(t)
    }

    fn texts(d: &Value) -> Vec<String> {
        d["content"].as_array().unwrap().iter().map(adf::text_of).collect()
    }

    /// A person deletes the end marker and types below: the hub's next write never takes their words for its own,
    /// and the write after that replaces only the hub's new section.
    #[test]
    fn a_lone_start_marker_never_swallows_what_people_typed() {
        let first = with_section(None, "TEAM-1 on the team board.");
        let mut edited = first.clone();
        let nodes = edited["content"].as_array_mut().unwrap();
        nodes.retain(|n| !is_marker(n, END));
        nodes.push(para("Typed after the hub's lines."));
        assert_eq!(section(Some(&edited)), None, "a start with no end is no section");
        let second = with_section(Some(&edited), "TEAM-1 on the team board.\nModules: TEAM-2.");
        assert!(texts(&second).contains(&"Typed after the hub's lines.".to_string()), "{second}");
        assert_eq!(section(Some(&second)).as_deref(), Some("TEAM-1 on the team board.\nModules: TEAM-2."));
        let third = with_section(Some(&second), "TEAM-1 on the team board.\nModules: TEAM-2, TEAM-3.");
        let t = texts(&third);
        assert!(t.contains(&"Typed after the hub's lines.".to_string()), "{t:?}");
        assert_eq!(t.len(), texts(&second).len(), "the hub's section replaced in place: {t:?}");
        assert_eq!(section(Some(&third)).as_deref(), Some("TEAM-1 on the team board.\nModules: TEAM-2, TEAM-3."));
        // An end marker before any start pairs with nothing either.
        let stray = json!({"type": "doc", "version": 1, "content": [para(END), para("mine"), para(START), para("hub"), para(END)]});
        assert_eq!(section(Some(&stray)).as_deref(), Some("hub"));
    }

    /// A story the first team hub made carries its one unfenced line; the first fenced write drops it, and keeps
    /// everything else.
    #[test]
    fn the_first_write_drops_the_first_hubs_unfenced_line() {
        let old = json!({"type": "doc", "version": 1, "content": [
            para("TEAM-1 on the team board (written by loom). Status follows its items' facts."),
            para("Why: renewals slip.")]});
        let d = with_section(Some(&old), "TEAM-1 on the team board.");
        let t = texts(&d);
        assert_eq!(t[0], "Why: renewals slip.");
        assert!(!t.iter().any(|l| l.contains("(written by loom)")), "{t:?}");
        assert_eq!(section(Some(&d)).as_deref(), Some("TEAM-1 on the team board."));
    }

    #[test]
    fn only_a_changed_first_line_is_a_link_change() {
        assert!(only_link_changed("A: https://a\nrest", "A: https://b\nrest"));
        assert!(!only_link_changed("A: https://a\nrest", "A: https://a\nmore"));
        assert!(!only_link_changed("A: https://a\nrest", "A: https://b\nmore"));
        assert!(!only_link_changed("same", "same"));
    }

    #[test]
    fn a_failing_card_waits_longer_each_time_up_to_a_day() {
        let mins = |n| retry_after(n).as_secs() / 60;
        assert_eq!((mins(1), mins(2), mins(3)), (15, 30, 60));
        assert_eq!(mins(8), 24 * 60);
        assert_eq!(mins(40), 24 * 60);
    }
}
