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
        about: "Your own GitHub logins, comma-separated: full throttle lets agents merge only in repos under these, never an organisation's",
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
        about: "Each worktree's cargo builds go to <root>/<worktree> unless CARGO_TARGET_DIR is set; empty is off",
    },
    Spec {
        key: "clean.auto_below_gb",
        kind: Kind::Count,
        fallback: "12",
        about: "Below this much free disk, `loom clean` runs on its own before a heavy run and tells the room",
    },
    Spec {
        key: "clean.worktrees",
        kind: Kind::Text,
        fallback: "",
        about: "Where builders' worktrees live; `loom clean` removes the merged, unchanged, unclaimed ones",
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
        key: "clean.build_idle",
        kind: Kind::Duration,
        fallback: "2h",
        about: "A build folder untouched this long whose worktree is gone is removed by `loom clean` and before heavy runs",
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
}

fn stored(r: &dyn Reader) -> Result<BTreeMap<String, String>> {
    Ok(r.meta(STORED)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
}

fn default_of(cfg: &crate::config::Config, s: &Spec) -> String {
    // Who merges is the owner's own call: a config file (loom.toml, `LOOM_CONFIG`) never sets it, since an agent can
    // write one.
    if needs_confirmation(s.key) || crate::owner::Act::of_key(s.key).critical() {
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

/// The owner makes `edit` to a setting that needs no confirmation; in force at the next read.
pub fn change(tx: &mut dyn Tx, ctx: &Ctx, key: &str, edit: Edit, why: Option<&str>) -> Result<Setting> {
    let s = spec(key)?;
    let ctx = owners_setting(ctx, key, edit)?;
    if needs_confirmation(key) {
        return Err(Error::refused(format!(
            "{key} changes only once the owner confirmed the exact repos it names: in a terminal, on the board's \
             Settings, or with his system check for an agent's `loom setting set`, `add` or `rm`"
        )));
    }
    let stored = match edit {
        Edit::To(v) => v.map(|v| check(s, v)).transpose()?,
        Edit::Add(_) | Edit::Remove(_) => Some(list_edited(s, &get(&*tx, ctx.cfg, key)?, edit)?),
    };
    write(tx, &ctx, key, stored, why)
}

/// `before` with `edit`'s entries added or removed, for a list setting that names no repos.
fn list_edited(s: &Spec, before: &str, edit: Edit) -> Result<String> {
    if s.kind != Kind::List {
        return Err(Error::usage(format!(
            "{} holds one value, not a list: `loom setting set {} <value>`",
            s.key, s.key
        )));
    }
    match edit {
        Edit::Add(v) => Ok(list::with(before, &check(s, v)?, false)),
        Edit::Remove(v) => {
            list::without(s.key, before, &list::entries(v).into_iter().map(String::from).collect::<Vec<_>>())
        }
        Edit::To(v) => Ok(v.map(|v| check(s, v)).transpose()?.unwrap_or_default()),
    }
}

/// Settings the owner confirms before they change: who merges and which repos merge on local proof, whose words name
/// their exact repos.
pub fn needs_confirmation(key: &str) -> bool {
    key == merge::AGENT_REPOS || key == super::local_proof::LOCAL_PROOF_REPOS
}

/// What the owner confirms before `edit` changes `key`: loom's words for the change against the value in force (each
/// repo added or taken away, whole), and as its identity the value as it will be stored, with GitHub's ids (`ids`).
pub fn confirmation(r: &dyn Reader, cfg: &Config, key: &str, edit: Edit, ids: &merge::RepoIds) -> Result<Confirmation> {
    Ok(confirmed_change(r, cfg, key, edit, ids)?.0)
}

/// The confirmation for `edit` (`confirmation`) and the value it stores (None: back to the default).
fn confirmed_change(
    r: &dyn Reader,
    cfg: &Config,
    key: &str,
    edit: Edit,
    ids: &merge::RepoIds,
) -> Result<(Confirmation, Option<String>)> {
    let before = get(r, cfg, key)?;
    let after = edited(cfg, key, &before, edit, ids)?;
    let stored = after.clone().unwrap_or_default();
    let words = match key {
        super::local_proof::LOCAL_PROOF_REPOS => super::local_proof::change_words(cfg, &before, &stored),
        merge::AGENT_REPOS => merge::change_words(&before, &stored),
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
    Ok((Confirmation { words, identity: stored }, after))
}

/// What `key` stores once `edit` changes `before`: a whole value as `stored_form` makes it, or `before` with the
/// entries added (each in place of the entry of its name) or removed. None: back to the default.
fn edited(cfg: &Config, key: &str, before: &str, edit: Edit, ids: &merge::RepoIds) -> Result<Option<String>> {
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
            match (before.trim(), added.as_str()) {
                (_, "*") => Ok(Some(added)),
                ("*", _) => Err(all_repos()),
                _ if needs_confirmation(key) => Ok(Some(list::with(before, &added, true))),
                _ => Ok(Some(list::with(before, &added, false))),
            }
        }
        Edit::Remove(v) => {
            let names = match needs_confirmation(key) {
                true => merge::repo_names(cfg, &check(spec(key)?, v)?)?,
                false => list::entries(v).into_iter().map(String::from).collect(),
            };
            if before.trim() == "*" && names.iter().any(|n| n != "*") {
                return Err(all_repos());
            }
            list::without(key, before, &names).map(Some)
        }
    }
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
    let (now, stored) = confirmed_change(&*tx, ctx.cfg, key, edit, &ids)?;
    let ctx = match ctx.is_human() {
        true => owners_setting(ctx, key, edit)?,
        false => ctx.clone(),
    };
    let owner = super::proven::owner_confirmed(&ctx, confirmed.confirmation, &now, confirmed.proven)?;
    write(tx, &owner, key, stored, why)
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
    Ok(list(&*tx, ctx.cfg)?.into_iter().find(|x| x.key == key).expect("a known key"))
}

/// Every setting with its value and provenance.
pub fn list(r: &dyn Reader, cfg: &crate::config::Config) -> Result<Vec<Setting>> {
    let all = stored(r)?;
    let changes = r.events(&EventQuery { kinds: vec![ty::SETTING_SET.into()], ..Default::default() })?;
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
