//! Runtime settings (v3): limits and policies the owner changes without a reinstall. loom.toml's `[settings]` holds
//! the defaults; a change is stored in meta and recorded as a `setting.set` event (who, when, the value, why), so
//! every value in force says where it came from.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Serialize;
use serde_json::json;

use crate::clock::{Ts, parse_duration};
use crate::domain::event::ty;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

use super::proven::{Confirmation, Proven};
use super::{Ctx, emit, merge};
use crate::config::Config;

pub mod list;

const STORED: &str = "settings";
/// The longest entry of a list setting, and the longest value of a text one.
const ENTRY_CHARS: usize = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Duration,
    Count,
    Text,
    Flag,
    /// Comma-separated entries, changed whole (`set`) or entry by entry (`add`, `rm`).
    List,
}

/// A change to a setting: a whole new value (`None`: back to its default), or entries, comma separated, added to or
/// removed from a list setting.
#[derive(Clone, Copy, Debug)]
pub enum Edit<'a> {
    To(Option<&'a str>),
    Add(&'a str),
    Remove(&'a str),
}

impl<'a> Edit<'a> {
    /// The text whose repos need GitHub's ids: none for a removal.
    fn named(self) -> Option<&'a str> {
        match self {
            Edit::To(v) => v,
            Edit::Add(v) => Some(v),
            Edit::Remove(_) => None,
        }
    }
}

pub struct Spec {
    pub key: &'static str,
    pub kind: Kind,
    /// Used when loom.toml has no default for the key.
    pub fallback: &'static str,
    pub about: &'static str,
}

/// The longest one proof may unlock ordinary owner acts for.
const UNLOCK_FOR_MAX: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

pub const SPECS: &[Spec] = &[
    Spec {
        key: crate::owner::UNLOCK_FOR,
        kind: Kind::Duration,
        fallback: "8h",
        about: "One Touch ID (or password) unlocks your everyday owner acts on this Mac for this long, in every terminal; critical acts (grants, full throttle, prod, secrets, money, who merges, deletes, who you are) still ask each time. At most 24h; 0 asks once per command",
    },
    Spec {
        key: super::throttle::OWN_LOGINS,
        kind: Kind::Text,
        fallback: "",
        about: "Your own GitHub logins, comma-separated: full throttle lets agents merge in repos under these and the organisations they belong to",
    },
    Spec {
        key: super::throttle::SKIP_ORGS,
        kind: Kind::List,
        fallback: "",
        about: "Organisations of your GitHub logins that full throttle never covers (`loom setting add` and `rm`)",
    },
    Spec {
        key: "cards.fresh_for",
        kind: Kind::Duration,
        fallback: "30m",
        about: "A session card names the item its facts of this long name, and shows requests this recent as waits",
    },
    Spec {
        key: "sync.gh_timeout",
        kind: Kind::Duration,
        fallback: "60s",
        about: "Each gh call loom makes is stopped after this long and recorded as a failed sync",
    },
    Spec {
        key: crate::gh::snapshot::CI_SETTLE_KEY,
        kind: Kind::Duration,
        fallback: "60s",
        about: "A PR head's CI counts as green only this long after GitHub first showed it, so checks an app registers late are waited for",
    },
    Spec {
        key: "sync.stale_after",
        kind: Kind::Duration,
        fallback: "15m",
        about: "GitHub data older than this shows as stale, with its cause and fix, in the brief, Home, Now and status",
    },
    Spec {
        key: "room.window",
        kind: Kind::Duration,
        fallback: "7d",
        about: "The room lists a channel per repo and item with messages this recent, and counts open requests in it",
    },
    Spec {
        key: "room.page",
        kind: Kind::Count,
        fallback: "50",
        about: "Top-level messages one page of a room channel shows",
    },
    Spec {
        key: "cockpit.recent_window",
        kind: Kind::Duration,
        fallback: "24h",
        about: "A new question matching one answered this recently is not asked again: the same question takes its answer, a similar one is refused with it",
    },
    Spec {
        key: "cockpit.min_question_words",
        kind: Kind::Count,
        fallback: "30",
        about: "A question for you through the pop-up needs at least this many words, so it carries its context",
    },
    Spec {
        key: "cockpit.distinct_words",
        kind: Kind::List,
        fallback: "qa,prod,production,staging,preprod,dev",
        about: "Environment words: two asks naming different ones are two questions, however alike their wording",
    },
    Spec {
        key: "cockpit.similar_pct",
        kind: Kind::Count,
        fallback: "45",
        about: "A new question this alike an open or recently answered one is the same need: shared words in percent, +20 for a shared item or for naming its asker",
    },
    Spec {
        key: "cockpit.hold",
        kind: Kind::Duration,
        fallback: "30m",
        about: "While you are away, a session's question waits this long for your answer on the Now page",
    },
    Spec {
        key: super::decide::CRITICAL_ONLY,
        kind: Kind::Flag,
        fallback: "on",
        about: "Agents' code-only asks (--routine naming, structure, style, tests, refactor, perf, docs, design or order) are answered at once with their recommended option and listed by kind in `loom decide digest`, unless their words name prod, money, secrets, deletes, access or outside messages; every other ask waits for you. The kind is the agent's claim, shown in the digest. Off: every ask waits for you",
    },
    Spec {
        key: merge::AGENT_REPOS,
        kind: Kind::List,
        fallback: "",
        about: "Repos (keys or names, comma separated, * for all) whose ready PRs the agent that owns them merges; every other repo's ready PR waits on Needs you for you to merge; `loom setting add` and `rm` change one repo at a time",
    },
    Spec {
        key: super::local_proof::LOCAL_PROOF_REPOS,
        kind: Kind::List,
        fallback: "",
        about: "Repos (keys or names, comma separated) whose PRs may merge when GitHub refuses to start their CI, on loom's own passing runs of the repo's [local_proof] checks in a fresh export of the head commit (`loom pr prove`); a red CI that ran still blocks",
    },
    Spec {
        key: "cockpit.away_after",
        kind: Kind::Duration,
        fallback: "20m",
        about: "With no prompt from you in a terminal for this long, you count as away",
    },
    Spec {
        key: "delivery.reply_by",
        kind: Kind::Duration,
        fallback: "10m",
        about: "A request with no reply this long after it was sent (or past its --by) is sent again once, waking its recipient",
    },
    Spec {
        key: "delivery.escalate_after",
        kind: Kind::Duration,
        fallback: "10m",
        about: "A request still unanswered this long after it was sent again goes to the supervisor, and Home and Now show who isn't answering",
    },
    Spec {
        key: "delivery.decision_stuck_after",
        kind: Kind::Duration,
        fallback: "1h",
        about: "An owner decision open this long is shown to the session that asked it, once, so it can put it to you again",
    },
    Spec {
        key: "delivery.unreachable_after",
        kind: Kind::Duration,
        fallback: "5m",
        about: "A session whose wake module (the plugin's hooks module) is silent this long shows as unreachable on Home and Now, with the cause and the fix",
    },
    Spec {
        key: "session.terminal",
        kind: Kind::Text,
        fallback: "",
        about: "Terminal `loom session resume` and `restore` open tabs in: ghostty, terminal or iterm; empty picks one",
    },
    Spec {
        key: "session.restore_within",
        kind: Kind::Duration,
        fallback: "24h",
        about: "`loom session restore` reopens sessions cut off within this long of the latest one cut off",
    },
    Spec {
        key: "session.describe_account",
        kind: Kind::Text,
        fallback: "",
        about: "Claude account folder that pays for description refreshes (e.g. .claude-two); empty: the session's own",
    },
    Spec {
        key: "scheduler.cache_ttl",
        kind: Kind::Duration,
        fallback: "24h",
        about: "A passing heavy run on the same tree and command is reused for this long",
    },
    Spec {
        key: "capacity.laptop_builders",
        kind: Kind::Count,
        fallback: "0",
        about: "Builders at once on this laptop, every pool and account together (0: no laptop-wide limit, only each pool's)",
    },
    Spec {
        key: "rules.loom_repo",
        kind: Kind::Text,
        fallback: "",
        about: "The repo key loom's own code lives in, for rules scoped to loom; empty: loom-scoped rules apply nowhere",
    },
    Spec {
        key: "scheduler.target_root",
        kind: Kind::Text,
        fallback: "",
        about: "A repo's worktrees share one cargo build folder per toolchain, <root>/<repo>-<id>-<toolchain>, \
                unless CARGO_TARGET_DIR is set: an absolute path, `~/…`, or `cache` for the user's cache folder; \
                empty is off",
    },
    Spec {
        key: "clean.worktrees",
        kind: Kind::Text,
        fallback: "",
        about: "Where builders' worktrees live; `loom clean` removes the merged, unchanged, unclaimed ones",
    },
    Spec {
        key: "clean.shared_keep_gb",
        kind: Kind::Count,
        fallback: "2",
        about: "GB of workspace build outputs all shared cargo folders keep together, most recently used first; the \
                older ones go before a heavy run the disk does not admit, and in `loom clean --apply`. A folder unused \
                for 14 days or for a toolchain no longer installed goes whole",
    },
    Spec {
        key: "rules.reinject_every",
        kind: Kind::Count,
        fallback: "150",
        about: "A repo's rules go back into an agent's context after this many tool calls (and after each compaction, and on its first edit in the repo); 0 is off",
    },
    Spec {
        key: "rules.reinject_chars",
        kind: Kind::Count,
        fallback: "1500",
        about: "The most characters one re-injection of a repo's rules, or one edit's advice, may add to an agent's context",
    },
    Spec {
        key: "load.max_items",
        kind: Kind::Count,
        fallback: "6",
        about: "A person or session holding more open items on now than this is flagged as overloaded on Home and in `loom today`",
    },
    Spec {
        key: "team.asks",
        kind: Kind::Flag,
        fallback: "on",
        about: "Teammates' asks and requests reach the session they name as data, and your sessions may ask teammates; off: theirs are held for you and yours are refused",
    },
    Spec {
        key: "team.handoffs",
        kind: Kind::Flag,
        fallback: "on",
        about: "Teammates may hand you work and the team board's assignments land on your board; off: hand-overs and assignments are held for you and you hand none over",
    },
    Spec {
        key: "team.secrets",
        kind: Kind::Flag,
        fallback: "on",
        about: "Teammates may send you secrets, end-to-end encrypted, shown to you once; off: the hub refuses theirs and you send none",
    },
    Spec {
        key: "team.files",
        kind: Kind::Flag,
        fallback: "on",
        about: "Teammates may send you files up to 10 MB, end-to-end encrypted; off: the hub refuses theirs and you send none",
    },
    Spec {
        key: "team.by_work",
        kind: Kind::Flag,
        fallback: "on",
        about: "Your sessions may address teammates by work (`--to ITEM-n`, a PR URL, `repo:NAME`): it reaches the teammate session that holds it; off: such a send to a teammate is refused",
    },
    Spec {
        key: "team.claims",
        kind: Kind::Flag,
        fallback: "on",
        about: "Your sessions' claims (items, branches, PRs, areas) are shared with teammates, and a push, PR or merge into a teammate's claim warns; off: none are shared or checked",
    },
    Spec {
        key: "team.handoff_context",
        kind: Kind::Flag,
        fallback: "on",
        about: "A hand-over to or from a teammate carries its context (handoff note, branch, PRs, worktree, open asks) into the receiver's brief; off: only the item and its claims move",
    },
    Spec {
        key: "team.deps",
        kind: Kind::Flag,
        fallback: "on",
        about: "Your items may wait on a teammate's item (`loom work after`), and the session holding yours is told when theirs merges or ships; off: refused and not watched",
    },
    Spec {
        key: "team.attachments",
        kind: Kind::Flag,
        fallback: "on",
        about: "Your sessions may send teammates' sessions files as data (logs, screenshots, diffs; text or images up to 10 MB, end-to-end encrypted) and theirs reach yours; off: refused both ways",
    },
    Spec {
        key: "team.receipts",
        kind: Kind::Flag,
        fallback: "on",
        about: "Teammates see when their messages to you were delivered and read, and you see the same for yours; off: your laptop reports none and shows none",
    },
    Spec {
        key: super::principles::FIRST_PRINCIPLES,
        kind: Kind::Flag,
        fallback: "off",
        about: "First principles: plans, reviews and agents' owner asks must say what they inherited and why it is right, or loom refuses them; off: no check and no reminder",
    },
    Spec {
        key: super::principles::NO_SELF_LIMITS,
        kind: Kind::Flag,
        fallback: "off",
        about: "No self-limits: a subagent's report that claims it can't, or hands work off, with nothing tried in its turn is pushed back once (main stops are not checked) until it does the work or proves the limit (a failed call on it, or `loom limit prove` with that call's output), and an agent's owner ask says why an agent can't do it; off: no check and no reminder (the hand-back hook still starts, reads this switch and exits)",
    },
    Spec {
        key: super::principles::SKIP_REPOS,
        kind: Kind::List,
        fallback: "",
        about: "Repos where both principle checks stay off even when switched on (`loom setting add` and `rm`): a [gh.repos] key, a repo name or owner/name, each meaning the same repo at every check",
    },
];

pub fn spec(key: &str) -> Result<&'static Spec> {
    SPECS.iter().find(|s| s.key == key).ok_or_else(|| {
        let known: Vec<&str> = SPECS.iter().map(|s| s.key).collect();
        Error::usage(format!("no setting {key}; settings are {}", known.join(", ")))
    })
}

/// Where a value in force came from.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Setting {
    pub key: String,
    pub kind: Kind,
    pub value: String,
    pub default: String,
    pub about: String,
    /// `default` (loom.toml or built in) or `set`.
    pub from: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set_at: Option<Ts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// A change asks for the owner's system check (Touch ID): who the owner is or how he is proven, money, who
    /// merges, a private link (`owner::Act`); never on a database born without owner proof.
    pub needs_proof: bool,
}

fn stored(r: &dyn Reader) -> Result<BTreeMap<String, String>> {
    Ok(r.meta(STORED)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
}

fn default_of(cfg: &crate::config::Config, s: &Spec) -> String {
    // Who merges and what the principles demand are the owner's own call: a config file (loom.toml, `LOOM_CONFIG`)
    // never sets them, since an agent can write one.
    if needs_confirmation(s.key) || crate::owner::Act::of_key(s.key).critical() || s.key.starts_with("principles.") {
        return s.fallback.to_string();
    }
    cfg.settings.get(s.key).cloned().unwrap_or_else(|| s.fallback.to_string())
}

/// The value in force for `key`.
pub fn get(r: &dyn Reader, cfg: &crate::config::Config, key: &str) -> Result<String> {
    let s = spec(key)?;
    Ok(stored(r)?.remove(key).unwrap_or_else(|| default_of(cfg, s)))
}

pub fn duration(r: &dyn Reader, cfg: &crate::config::Config, key: &str) -> Result<Duration> {
    let v = get(r, cfg, key)?;
    parse_duration(&v).or_else(|_| parse_duration(spec(key)?.fallback))
}

/// Whether `key` is at loom's own default: nobody set it, the user's config file does not set it (even to the
/// built-in value), and no other layer changed it from the built-in value.
pub fn is_default(r: &dyn Reader, cfg: &crate::config::Config, key: &str) -> Result<bool> {
    let s = spec(key)?;
    Ok(!stored(r)?.contains_key(key) && !cfg.user_settings.contains(key) && default_of(cfg, s) == s.fallback)
}

/// A flag setting: on unless it is set (or defaults) to `off`.
pub fn flag(r: &dyn Reader, cfg: &crate::config::Config, key: &str) -> Result<bool> {
    Ok(get(r, cfg, key)?.trim() != "off")
}

/// When the flag `key` last went from off to on by a stored change; None when no change turned it on.
pub fn turned_on_at(r: &dyn Reader, key: &str) -> Result<Option<Ts>> {
    let fallback = spec(key)?.fallback;
    let q = EventQuery { kinds: vec![ty::SETTING_SET.into()], subject: Some(key.into()), ..Default::default() };
    let (mut on, mut since) = (fallback.trim() != "off", None);
    for e in r.events(&q)? {
        let now_on = e.data.get("value").and_then(|v| v.as_str()).unwrap_or(fallback).trim() != "off";
        if now_on && !on {
            since = Some(e.ts);
        }
        on = now_on;
    }
    Ok(since)
}

/// Refuses with the way back on when the flag `key` is off; `what` names what it stops.
pub fn need_flag(r: &dyn Reader, cfg: &crate::config::Config, key: &str, what: &str) -> Result<()> {
    if flag(r, cfg, key)? {
        return Ok(());
    }
    Err(Error::refused(format!(
        "{what}: switched off on this laptop ({key} = off); the owner turns it on with `loom setting set {key} on` or \
         on the board's Settings page"
    )))
}

pub fn count(r: &dyn Reader, cfg: &crate::config::Config, key: &str) -> Result<u64> {
    let v = get(r, cfg, key)?;
    Ok(v.trim().parse().unwrap_or_else(|_| spec(key).ok().and_then(|s| s.fallback.parse().ok()).unwrap_or(0)))
}

/// A value as `set` stores it (trimmed and checked against its kind).
pub fn normalized(key: &str, value: &str) -> Result<String> {
    check(spec(key)?, value)
}

fn check(s: &Spec, value: &str) -> Result<String> {
    let v = value.trim();
    match s.kind {
        Kind::Duration => {
            let d = parse_duration(v)?;
            if s.key == crate::owner::UNLOCK_FOR && d > UNLOCK_FOR_MAX {
                return Err(Error::usage(format!("{} is at most 24h", s.key)));
            }
        }
        Kind::Count => {
            v.parse::<u64>().map_err(|_| Error::usage(format!("{} is a whole number, not {v:?}", s.key)))?;
        }
        Kind::Flag => {
            if !matches!(v, "on" | "off") {
                return Err(Error::usage(format!("{} is on or off", s.key)));
            }
        }
        Kind::Text => {
            if v.chars().count() > ENTRY_CHARS || v.contains('\n') {
                return Err(Error::usage(format!("{} is one line of at most {ENTRY_CHARS} characters", s.key)));
            }
        }
        Kind::List => {
            if v.contains('\n') || list::entries(v).iter().any(|e| e.chars().count() > ENTRY_CHARS) {
                return Err(Error::usage(format!(
                    "{} is one line of comma-separated entries, each at most {ENTRY_CHARS} characters",
                    s.key
                )));
            }
        }
    }
    Ok(v.to_string())
}

/// The owner changes a setting that needs no confirmation (`None` goes back to the default); in force at the next
/// read.
pub fn set(tx: &mut dyn Tx, ctx: &Ctx, key: &str, value: Option<&str>, why: Option<&str>) -> Result<Setting> {
    change(tx, ctx, key, Edit::To(value), why)
}

/// The owner makes `edit` to a setting that needs no confirmation; in force at the next read. A repo grant that
/// would stay as it is (the board saving it unchanged) is left so quietly; any other change to it needs his
/// confirmation (`set_confirmed`).
pub fn change(tx: &mut dyn Tx, ctx: &Ctx, key: &str, edit: Edit, why: Option<&str>) -> Result<Setting> {
    list_only(spec(key)?, edit)?;
    let ctx = owners_setting(ctx, key, edit)?;
    if needs_confirmation(key) {
        let mut ids = held_ids(&get(&*tx, ctx.cfg, key)?);
        ids.extend(merge::synced_repo_ids(&*tx)?);
        if let (Edit::To(_), Ok(None)) = (edit, pending(&*tx, ctx.cfg, key, edit, &ids)) {
            return current(&*tx, ctx.cfg, key);
        }
        return Err(Error::refused(format!(
            "{key} changes only once the owner confirmed the exact repos it names: in a terminal, on the board's \
             Settings, or with his system check for an agent's `loom setting set`, `add` or `rm`"
        )));
    }
    match pending(&*tx, ctx.cfg, key, edit, &merge::RepoIds::new())? {
        Some((_, stored)) => write(tx, &ctx, key, stored, why),
        None => unchanged(&*tx, ctx.cfg, key, edit),
    }
}

/// Entries are added to or removed from a list setting only.
fn list_only(s: &Spec, edit: Edit) -> Result<()> {
    match (edit, s.kind) {
        (Edit::To(_), _) | (_, Kind::List) => Ok(()),
        _ => Err(Error::usage(format!("{} holds one value, not a list: `loom setting set {} <value>`", s.key, s.key))),
    }
}

/// An edit that changes nothing: a whole value leaves the setting as it is, with nothing written and nobody asked;
/// an entry added or removed is refused.
pub fn unchanged(r: &dyn Reader, cfg: &Config, key: &str, edit: Edit) -> Result<Setting> {
    match edit {
        Edit::To(_) => current(r, cfg, key),
        Edit::Add(_) | Edit::Remove(_) => Err(Error::usage(format!("{key} already holds that: nothing to change"))),
    }
}

fn current(r: &dyn Reader, cfg: &Config, key: &str) -> Result<Setting> {
    Ok(list(r, cfg)?.into_iter().find(|x| x.key == key).expect("a known key"))
}

/// GitHub's ids for the repos a stored grant names.
fn held_ids(stored: &str) -> merge::RepoIds {
    let ids = list::entries(stored).into_iter().filter_map(|e| Some((list::name(e), list::id(e)?.parse().ok()?)));
    ids.map(|(name, id)| (name.to_ascii_lowercase(), id)).collect()
}

/// Settings the owner confirms before they change: who merges and which repos merge on local proof, whose words name
/// their exact repos.
pub fn needs_confirmation(key: &str) -> bool {
    key == merge::AGENT_REPOS || key == super::local_proof::LOCAL_PROOF_REPOS
}

/// What the owner confirms before `edit` changes `key`: loom's words for the change against the value in force (each
/// repo added or taken away, whole), and as its identity the value as it will be stored, with GitHub's ids (`ids`).
/// None when nothing changes, so the owner is never asked to confirm nothing.
pub fn confirmation(
    r: &dyn Reader,
    cfg: &Config,
    key: &str,
    edit: Edit,
    ids: &merge::RepoIds,
) -> Result<Option<Confirmation>> {
    Ok(confirmed_change(r, cfg, key, edit, ids)?.map(|(c, _)| c))
}

/// The confirmation for `edit` (`confirmation`) and the value it stores (None: back to the default).
fn confirmed_change(
    r: &dyn Reader,
    cfg: &Config,
    key: &str,
    edit: Edit,
    ids: &merge::RepoIds,
) -> Result<Option<(Confirmation, Option<String>)>> {
    let Some((before, after)) = pending(r, cfg, key, edit, ids)? else { return Ok(None) };
    let stored = after.clone().unwrap_or_default();
    let words = match key {
        super::local_proof::LOCAL_PROOF_REPOS => super::local_proof::change_words(cfg, &before, &stored),
        merge::AGENT_REPOS => merge::change_words(&before, &stored),
        _ if after.is_none() => reset_words(cfg, key)?,
        _ => super::proven::setting_prompt(key, &stored)
            .ok_or_else(|| Error::usage("this value is too long to show whole in one confirmation"))?,
    };
    let shown = words.chars().count();
    if shown > super::proven::WORDS_MAX {
        return Err(Error::usage(format!(
            "this change is too long to show whole in one confirmation ({shown} characters, at most {}): change fewer \
             entries at a time with `loom setting add {key}` or `loom setting rm {key}`",
            super::proven::WORDS_MAX
        )));
    }
    Ok(Some((Confirmation { words, identity: stored }, after)))
}

/// A reset says the value it goes back to, never the empty stored form.
fn reset_words(cfg: &Config, key: &str) -> Result<String> {
    let default = default_of(cfg, spec(key)?);
    let shown = if default.is_empty() { "empty" } else { default.as_str() };
    Ok(format!("change the loom setting {key} back to its default ({shown})"))
}

/// What `edit` makes of `key` against the value in force: that value, and what `key` stores then (None: back to the
/// default). None when a list setting would hold the same entries.
fn pending(
    r: &dyn Reader,
    cfg: &Config,
    key: &str,
    edit: Edit,
    ids: &merge::RepoIds,
) -> Result<Option<(String, Option<String>)>> {
    let before = get(r, cfg, key)?;
    let after = edited(cfg, key, &before, edit, ids)?;
    let same = list::diff(&before, after.as_deref().unwrap_or_default(), entries_by(key)).is_empty();
    Ok(match spec(key)?.kind == Kind::List && same {
        true => None,
        false => Some((before, after)),
    })
}

/// How a list setting knows its entries: a repo grant by repo name, any other whole.
fn entries_by(key: &str) -> list::By {
    match needs_confirmation(key) {
        true => list::By::Name,
        false => list::By::Whole,
    }
}

/// What `key` stores once `edit` changes `before`: a whole value as `stored_form` makes it, or `before` with the
/// entries added (each in place of a different one under its key) or removed. None: back to the default.
fn edited(cfg: &Config, key: &str, before: &str, edit: Edit, ids: &merge::RepoIds) -> Result<Option<String>> {
    let s = spec(key)?;
    list_only(s, edit)?;
    let grant = needs_confirmation(key);
    let all_repos = || {
        Error::usage(format!(
            "{key} gives agents every repo (*): `loom setting set {key} <repos>` names only the ones they merge"
        ))
    };
    match edit {
        Edit::To(None) => Ok(None),
        Edit::To(Some(v)) => stored_form(cfg, key, v, ids).map(Some),
        Edit::Add(v) => {
            let added = stored_form(cfg, key, v, ids)?;
            match (grant, before.trim(), added.as_str()) {
                (true, _, "*") => Ok(Some(added)),
                (true, "*", _) => Err(all_repos()),
                _ => Ok(Some(list::with(before, &added, entries_by(key), grant))),
            }
        }
        Edit::Remove(v) => {
            let gone = taken_away(cfg, key, &check(s, v)?)?;
            if grant && before.trim() == "*" && gone.iter().any(|g| g != "*") {
                return Err(all_repos());
            }
            list::without(key, before, &gone, entries_by(key)).map(Some)
        }
    }
}

/// The entries `value` takes away from `key`: for a repo grant each repo's canonical `owner/name`, with the `@id` it
/// was named with, or `*`; for any other list each entry.
fn taken_away(cfg: &Config, key: &str, value: &str) -> Result<Vec<String>> {
    let entries = list::entries(value).into_iter();
    if !needs_confirmation(key) {
        return Ok(entries.map(String::from).collect());
    }
    entries
        .map(|e| match (e, list::id(e)) {
            ("*", _) => Ok("*".to_string()),
            (_, None) => merge::repo_name(cfg, e),
            (_, Some(id)) => Ok(format!("{}@{id}", merge::repo_name(cfg, list::name(e))?)),
        })
        .collect()
}

/// The ids loom has for the repos `edit` names, the rest to ask GitHub (`merge::GrantIds::complete`); none for a
/// removal or another setting.
pub fn grant_ids(r: &dyn Reader, cfg: &Config, key: &str, edit: Edit) -> Result<merge::GrantIds> {
    match (needs_confirmation(key), edit.named()) {
        (true, Some(v)) => merge::grant_ids(r, cfg, v),
        _ => Ok(merge::GrantIds { known: merge::RepoIds::new(), unknown: Vec::new() }),
    }
}

/// A setting change the owner confirmed: what he was shown (`confirmation`), his proof when an agent's command asked
/// it, and GitHub's ids for the repos it names read again once he confirmed (`grant_ids`, completed from GitHub).
pub struct Confirmed<'a> {
    pub confirmation: &'a Confirmation,
    pub proven: Option<&'a Proven>,
    pub ids_after: &'a merge::RepoIds,
}

/// `edit` changes `key` as the owner confirmed it, checked again here, in the write, against the value in force and
/// the ids synced PRs give now (GitHub's own read after he confirmed for a repo with none): his own act, or an agent's
/// command with his proof of its words. A change to the list or to a repo's id while he confirmed changes nothing.
pub fn set_confirmed(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    key: &str,
    edit: Edit,
    why: Option<&str>,
    confirmed: &Confirmed,
) -> Result<Setting> {
    spec(key)?;
    let mut ids = confirmed.ids_after.clone();
    ids.extend(merge::synced_repo_ids(&*tx)?);
    let Some((now, stored)) = confirmed_change(&*tx, ctx.cfg, key, edit, &ids)? else {
        return unchanged(&*tx, ctx.cfg, key, edit);
    };
    let ctx = match ctx.is_human() {
        true => owners_setting(ctx, key, edit)?,
        false => ctx.clone(),
    };
    let owner = super::proven::owner_confirmed(&ctx, confirmed.confirmation, &now, confirmed.proven)?;
    write(tx, &owner, key, stored, why)
}

/// Whether `value` is one `key` takes, as `setting set` would read it; refused (naming why) when it isn't.
pub fn check_value(r: &dyn Reader, cfg: &Config, key: &str, value: &str) -> Result<()> {
    spec(key)?;
    pending(r, cfg, key, Edit::To(Some(value)), &merge::RepoIds::new()).map(|_| ())
}

/// The owner's own context to make `edit` to `key`.
fn owners_setting<'a>(ctx: &Ctx<'a>, key: &str, edit: Edit) -> Result<Ctx<'a>> {
    let act = crate::owner::Act::of_key(key);
    if act.critical() {
        // Who the owner is, how he is proven, money: his own, asked every time, never an agent's, whatever access.
        if !ctx.is_human() {
            return Err(Error::refused(format!(
                "{key} is the owner's own: he changes it in a terminal or on the board's Settings"
            )));
        }
        // Who merges was already shown with its exact repos (`confirmation`) before this write.
        if !needs_confirmation(key) {
            let words = match edit {
                Edit::To(v) => format!("change loom's setting {key} to {}", v.unwrap_or("its default")),
                Edit::Add(v) => format!("add {v} to loom's setting {key}"),
                Edit::Remove(v) => format!("remove {v} from loom's setting {key}"),
            };
            ctx.prove_owner_for(act, &words)?;
        }
        return Ok(ctx.clone());
    }
    // The principle switches decide what a review and a stop must show: the owner's own, but no system check.
    if key.starts_with("principles.") && !ctx.is_human() {
        return Err(Error::refused(format!(
            "{key} is the owner's own: he changes it in a terminal or on the board's Settings, never an agent, \
             whatever access"
        )));
    }
    let ctx = ctx.as_owner("settings are the owner's: `loom setting set` from a terminal, or the board's Settings")?;
    if needs_confirmation(key) && !ctx.is_human() {
        return Err(Error::refused(format!(
            "{key} is the owner's own: he changes it in a terminal or on the board's Settings, or confirms an agent's \
             `loom setting set` with his system check"
        )));
    }
    Ok(ctx)
}

/// A value as it is stored: checked against its kind, and for a repo grant the canonical repos it names with their
/// GitHub ids (`merge::canonical_repos`), for local proof each bound to its checks (`local_proof::stored_grant`).
fn stored_form(cfg: &Config, key: &str, value: &str, ids: &merge::RepoIds) -> Result<String> {
    let v = check(spec(key)?, value)?;
    match key {
        super::local_proof::LOCAL_PROOF_REPOS => {
            super::local_proof::stored_grant(cfg, &merge::canonical_repos(cfg, &v, ids)?)
        }
        _ if needs_confirmation(key) => merge::canonical_repos(cfg, &v, ids),
        _ => Ok(v),
    }
}

fn write(tx: &mut dyn Tx, ctx: &Ctx, key: &str, value: Option<String>, why: Option<&str>) -> Result<Setting> {
    let mut all = stored(&*tx)?;
    match &value {
        Some(v) => all.insert(key.to_string(), v.clone()),
        None => all.remove(key),
    };
    tx.set_meta(STORED, &serde_json::to_string(&all)?)?;
    let mut data = json!({"key": key, "value": value});
    if let Some(w) = why.map(str::trim).filter(|w| !w.is_empty()) {
        data["why"] = json!(w);
    }
    emit(tx, ctx, ctx.event(ty::SETTING_SET).subject(key).data(data))?;
    current(&*tx, ctx.cfg, key)
}

/// Every setting with its value and provenance.
pub fn list(r: &dyn Reader, cfg: &crate::config::Config) -> Result<Vec<Setting>> {
    let all = stored(r)?;
    let changes = r.events(&EventQuery { kinds: vec![ty::SETTING_SET.into()], ..Default::default() })?;
    let proof_on = crate::owner::proof_on(r)?;
    Ok(SPECS
        .iter()
        .map(|s| {
            let last = changes.iter().rev().find(|e| e.subject.as_deref() == Some(s.key));
            let value = all.get(s.key).cloned();
            Setting {
                key: s.key.into(),
                kind: s.kind,
                default: default_of(cfg, s),
                about: s.about.into(),
                from: if value.is_some() { "set" } else { "default" }.into(),
                set_by: last.filter(|_| value.is_some()).map(|e| e.actor_id.clone()),
                set_at: last.filter(|_| value.is_some()).map(|e| e.ts),
                why: last
                    .filter(|_| value.is_some())
                    .and_then(|e| e.data.get("why").and_then(|w| w.as_str()).map(str::to_string)),
                value: value.unwrap_or_else(|| default_of(cfg, s)),
                needs_proof: proof_on && crate::owner::Act::of_key(s.key).critical(),
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One proof unlocks ordinary acts for a day at most.
    #[test]
    fn the_unlock_window_is_at_most_a_day() {
        assert_eq!(normalized(crate::owner::UNLOCK_FOR, "24h").unwrap(), "24h");
        assert!(normalized(crate::owner::UNLOCK_FOR, "30h").is_err());
        assert!(normalized(crate::owner::UNLOCK_FOR, "30d").is_err());
    }
}
