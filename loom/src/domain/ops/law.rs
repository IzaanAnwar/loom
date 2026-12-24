//! Laws: the owner turns one kind of ask into a standing grant. A law matches the ask's kind, a structured key
//! recorded with the ask, never its words. Agents then act on it without asking, and each use leaves a receipt.
//! Prod, money, secrets, deletes and legal never become laws, and making one is a critical act.

use serde_json::{Value, json};

use super::{Ctx, emit};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::Event;
use crate::error::{Error, Result};
use crate::owner::Act;
use crate::store::{EventQuery, Reader, Tx};

/// Words in a key that make it a legal matter: licences, terms, privacy, contracts.
const LEGAL_WORDS: [&str; 9] =
    ["legal", "license", "licence", "terms", "privacy", "gdpr", "contract", "copyright", "tos"];
/// Words in a key that make it about secrets.
const SECRET_WORDS: [&str; 6] = ["secret", "token", "password", "vault", "credential", "key_file"];
/// The free-disk floor builds wait for.
pub const DISK_FLOOR: &str = "guard.min_disk_gb";
/// A disk-floor law never sets the floor under this many GB.
pub const LOWEST_FLOOR: f64 = 5.0;
/// Nor over this many: a floor no disk meets would stop every build.
pub const HIGHEST_FLOOR: f64 = 500.0;
const REPOS: &str = "gh.repos";

/// The only kinds of ask a law may cover; every other kind is refused (`refusal`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Adding `[gh.repos]` lines for repos of one GitHub owner (lowercased): never changing or removing one.
    Repos(String),
    /// Setting the free-disk floor (`guard.min_disk_gb`).
    DiskFloor,
}

/// Why a kind can never be a law.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Never {
    Prod,
    Money,
    Secret,
    Delete,
    Legal,
    /// Any other gate: the owner passes each one himself.
    Gate,
    /// Another critical act: who merges, who the owner is, grants.
    Critical(Act),
    /// A runtime setting: nothing acts on a setting law.
    Setting,
    /// Not one of the kinds a law may cover.
    Unlisted,
}

impl Never {
    pub fn words(self) -> String {
        match self {
            Never::Prod => "a prod release or gate".into(),
            Never::Money => "money, pricing or payments".into(),
            Never::Secret => "secrets and logins".into(),
            Never::Delete => "deleting data or others' work".into(),
            Never::Legal => "a legal matter".into(),
            Never::Gate => "a gate, which the owner passes each time".into(),
            Never::Critical(act) => format!("a critical act ({})", act.as_str()),
            Never::Setting => "a runtime setting, which nothing acts on as a law".into(),
            Never::Unlisted => format!(
                "not a kind a law may cover: only config:{REPOS}@<github owner> (adding that owner's repos) and \
                 config:{DISK_FLOOR}"
            ),
        }
    }
}

/// Why `kind` (as an ask or the owner names it) can never be a law; `None` for the kinds on the list.
pub fn refusal(kind: &str) -> Option<Never> {
    if Kind::parse(kind).is_ok() {
        return None;
    }
    let Some((class, what)) = kind.trim().split_once(':') else { return Some(Never::Unlisted) };
    let key = what.trim().to_ascii_lowercase();
    Some(match class {
        "gate" if matches!(key.as_str(), "prod" | "release") => Never::Prod,
        "gate" => Never::Gate,
        "secret" => Never::Secret,
        "delete" => Never::Delete,
        "setting" => never_key(&key).unwrap_or(Never::Setting),
        "config" => never_key(&key).unwrap_or(Never::Unlisted),
        _ => Never::Unlisted,
    })
}

/// Why a config key may never be under a law, by its own name.
fn never_key(key: &str) -> Option<Never> {
    if LEGAL_WORDS.iter().any(|w| key.split(['.', '_', '-']).any(|part| part == *w)) {
        return Some(Never::Legal);
    }
    if SECRET_WORDS.iter().any(|w| key.contains(w)) {
        return Some(Never::Secret);
    }
    match Act::of_key(key) {
        Act::Ordinary => None,
        Act::Money => Some(Never::Money),
        Act::Secret => Some(Never::Secret),
        Act::Prod => Some(Never::Prod),
        Act::Delete => Some(Never::Delete),
        act => Some(Never::Critical(act)),
    }
}

/// One key an agent's config change touches, as a law reads it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Touch {
    pub key: String,
    /// The key is new: the change adds it, changing and removing nothing.
    pub added: bool,
    /// For a `[gh.repos]` line, the GitHub owner of the repo it names.
    pub repo_owner: Option<String>,
    /// For a number: its value in force now and the one asked for.
    pub number: Option<(f64, f64)>,
}

impl Kind {
    /// One of the listed kinds, exactly: `config:gh.repos@<owner>` or `config:guard.min_disk_gb`.
    pub fn parse(s: &str) -> Result<Kind> {
        let what = s.trim().strip_prefix("config:").ok_or_else(|| Error::usage(bad(s)))?.to_ascii_lowercase();
        if what == DISK_FLOOR {
            return Ok(Kind::DiskFloor);
        }
        match what.strip_prefix(REPOS).and_then(|r| r.strip_prefix('@')) {
            Some(owner) if github_owner(owner) => Ok(Kind::Repos(owner.to_string())),
            _ => Err(Error::usage(bad(s))),
        }
    }

    pub fn as_string(&self) -> String {
        match self {
            Kind::Repos(owner) => format!("config:{REPOS}@{owner}"),
            Kind::DiskFloor => format!("config:{DISK_FLOOR}"),
        }
    }

    /// The one listed kind a change is, if it is one: every key a new repo line of one owner, or the disk floor.
    pub fn of_change(touches: &[Touch]) -> Option<Kind> {
        let first = touches.first()?;
        let kind = match &first.repo_owner {
            Some(owner) => Kind::Repos(owner.to_ascii_lowercase()),
            None => Kind::DiskFloor,
        };
        kind.matches(touches).then_some(kind)
    }

    /// Whether every key of a change is of this kind.
    fn matches(&self, touches: &[Touch]) -> bool {
        !touches.is_empty()
            && touches.iter().all(|t| match self {
                Kind::Repos(owner) => {
                    t.added
                        && t.key.to_ascii_lowercase().starts_with(&format!("{REPOS}."))
                        && t.repo_owner.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(owner))
                }
                Kind::DiskFloor => t.key.eq_ignore_ascii_case(DISK_FLOOR),
            })
    }

    /// Whether a law of this kind lets a change through: a disk floor only goes up, to a finite value between the
    /// lowest and the highest.
    pub fn covers(&self, touches: &[Touch]) -> bool {
        self.matches(touches)
            && touches.iter().all(|t| match self {
                Kind::Repos(_) => true,
                Kind::DiskFloor => {
                    t.number.is_some_and(|(now, to)| to > now && (LOWEST_FLOOR..=HIGHEST_FLOOR).contains(&to))
                }
            })
    }

    /// What the law lets agents do, in the owner's words.
    pub fn label(&self) -> String {
        match self {
            Kind::Repos(owner) => format!(
                "Agents may add repos of {owner} to what loom syncs, a new [gh.repos] line each; they never change or \
                 remove one"
            ),
            Kind::DiskFloor => format!(
                "Agents may raise the free-disk floor builds wait for ({DISK_FLOOR}), raise only: never lower it, and \
                 never under {LOWEST_FLOOR} GB or over {HIGHEST_FLOOR} GB"
            ),
        }
    }
}

/// A GitHub owner's name: letters, digits and dashes.
fn github_owner(s: &str) -> bool {
    !s.is_empty() && s.len() <= 39 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn bad(s: &str) -> String {
    format!("{s:?} is not a kind a law may cover: {}", Never::Unlisted.words())
}

/// Whether every repo agents merge is theirs to merge (`merge.agent_repos = "*"`): a repo added then gets its
/// merges to agents too, more than a repo law grants.
fn agents_merge_all(r: &dyn Reader, cfg: &crate::config::Config) -> Result<bool> {
    let grant = super::settings::get(r, cfg, super::merge::AGENT_REPOS)?;
    Ok(grant.trim() == "*")
}

/// A law as the hall lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Law {
    pub id: String,
    pub kind: Kind,
    pub label: String,
    pub made_at: Ts,
    pub revoked_at: Option<Ts>,
    pub uses: u32,
    pub last_used: Option<Ts>,
}

fn events(r: &dyn Reader, kinds: &[&str]) -> Result<Vec<Event>> {
    r.events(&EventQuery { kinds: kinds.iter().map(|k| k.to_string()).collect(), ..Default::default() })
}

/// Every law, made order, with its receipts counted.
pub fn all(r: &dyn Reader) -> Result<Vec<Law>> {
    let mut laws = Vec::new();
    for e in events(r, &[ty::LAW_MADE])? {
        let (Some(id), Some(kind)) = (e.subject.clone(), e.data.get("kind").and_then(Value::as_str)) else { continue };
        let Ok(kind) = Kind::parse(kind) else { continue };
        laws.push(Law { id, label: kind.label(), kind, made_at: e.ts, revoked_at: None, uses: 0, last_used: None });
    }
    for e in events(r, &[ty::LAW_REVOKED, ty::LAW_USED])? {
        if let Some(law) = laws.iter_mut().find(|l| Some(&l.id) == e.subject.as_ref()) {
            if e.kind == ty::LAW_REVOKED {
                law.revoked_at.get_or_insert(e.ts);
            } else {
                law.uses += 1;
                law.last_used = Some(e.ts);
            }
        }
    }
    Ok(laws)
}

/// The standing law covering every key of an agent's change, if one does. A repo law covers nothing while agents
/// merge every repo: the new repo's merges would go to them too.
pub fn covering(r: &dyn Reader, cfg: &crate::config::Config, touches: &[Touch]) -> Result<Option<Law>> {
    let Some(kind) = Kind::of_change(touches).filter(|k| k.covers(touches)) else { return Ok(None) };
    if matches!(kind, Kind::Repos(_)) && agents_merge_all(r, cfg)? {
        return Ok(None);
    }
    Ok(all(r)?.into_iter().find(|l| l.revoked_at.is_none() && l.kind == kind))
}

/// A kind the owner may make a law, with the words his proof shows: refused for every kind not on the list.
pub fn proposal(kind: &str) -> Result<(Kind, String)> {
    if let Some(never) = refusal(kind) {
        return Err(Error::refused(format!("{} can't be a law: it is {}", kind.trim(), never.words())));
    }
    let kind = Kind::parse(kind)?;
    let words =
        format!("Make it a law: {}. Agents act on it without asking; you get a receipt each time.", kind.label());
    Ok((kind, words))
}

/// A kind the owner may make a law now, checked before his proof is asked: on the list, not a law already, and
/// for a repo law, not while agents merge every repo.
pub fn offer(r: &dyn Reader, cfg: &crate::config::Config, kind: &str) -> Result<(Kind, String)> {
    let (kind, words) = proposal(kind)?;
    if all(r)?.iter().any(|l| l.revoked_at.is_none() && l.kind == kind) {
        return Err(Error::refused(format!("{} is a law already", kind.as_string())));
    }
    if matches!(kind, Kind::Repos(_)) && agents_merge_all(r, cfg)? {
        return Err(Error::refused(format!(
            "agents merge every repo ({} = \"*\"), so a repo they add would be theirs to merge too: a repo law \
             would grant more than syncing, so it isn't offered while that holds",
            super::merge::AGENT_REPOS
        )));
    }
    Ok((kind, words))
}

/// The owner makes `kind` a law: refused for what can never be one, and a critical act, so his proof every time.
/// `answers` are the open asks of that kind the law settles now.
pub fn make(tx: &mut dyn Tx, ctx: &Ctx, kind: &str, answers: &[String]) -> Result<Law> {
    let (kind, words) = offer(&*tx, ctx.cfg, kind)?;
    let owner = ctx.as_owner_for(Act::Grant, &words, "only the owner makes a law")?;
    let n = events(&*tx, &[ty::LAW_MADE])?.len() + 1;
    let id = format!("L-{n}");
    for d in answers {
        let open = tx.decision(d)?.filter(|x| x.state == crate::domain::model::DecisionState::Open);
        if let Some(x) = open
            && kind_of(&*tx, &x.id)?.as_ref() == Some(&kind)
        {
            super::decide::answer(tx, &owner, &x.id, &format!("Yes, under {id}"))?;
        }
    }
    let data = json!({"kind": kind.as_string(), "label": kind.label(), "answers": answers});
    emit(tx, &owner, owner.event(ty::LAW_MADE).subject(id.as_str()).dedupe(format!("law:{n}")).data(data))?;
    all(&*tx)?.into_iter().find(|l| l.id == id).ok_or_else(|| Error::internal("the new law was not recorded"))
}

/// The owner revokes a law: the next ask of its kind asks him again.
pub fn revoke(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<Law> {
    let owner = ctx.as_owner("only the owner revokes a law")?;
    let law = all(&*tx)?.into_iter().find(|l| l.id == id).ok_or_else(|| Error::not_found("law", id))?;
    if law.revoked_at.is_none() {
        emit(tx, &owner, owner.event(ty::LAW_REVOKED).subject(id).data(json!({"kind": law.kind.as_string()})))?;
    }
    all(&*tx)?.into_iter().find(|l| l.id == id).ok_or_else(|| Error::not_found("law", id))
}

/// The receipt for one use: an agent acted under `law`; `what` says exactly what it did. It is no inbox item (that
/// would wake a session): the hall lists every receipt.
pub fn used(tx: &mut dyn Tx, ctx: &Ctx, law: &Law, what: &str) -> Result<()> {
    let data = json!({"kind": law.kind.as_string(), "what": crate::domain::mask::withhold_lines(what)});
    emit(tx, ctx, ctx.event(ty::LAW_USED).subject(law.id.as_str()).data(data))?;
    Ok(())
}

/// The kind an ask recorded (`law_kind` in its `decision.asked`), if any.
pub fn kind_of(r: &dyn Reader, decision: &str) -> Result<Option<Kind>> {
    let q = EventQuery {
        decision_id: Some(decision.to_string()),
        kinds: vec![ty::DECISION_ASKED.into()],
        limit: Some(1),
        ..Default::default()
    };
    Ok(r.events(&q)?
        .pop()
        .and_then(|e| e.data.get("law_kind").and_then(Value::as_str).and_then(|k| Kind::parse(k).ok())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(key: &str, added: bool, owner: Option<&str>) -> Touch {
        Touch { key: key.into(), added, repo_owner: owner.map(str::to_string), number: None }
    }

    #[test]
    fn only_the_listed_kinds_parse() {
        for s in ["config:gh.repos@weft-co", "config:guard.min_disk_gb"] {
            assert_eq!(Kind::parse(s).unwrap().as_string(), s);
        }
        assert_eq!(Kind::parse("config:GH.REPOS@Acme").unwrap(), Kind::Repos("acme".into()));
        for s in ["config:gh.repos", "config:gh", "config:gh.repos@", "config:gh.repos@a/b", "add the gh repos line"] {
            assert!(Kind::parse(s).is_err(), "{s}");
        }
    }

    #[test]
    fn each_never_class_is_refused() {
        assert_eq!(refusal("gate:prod"), Some(Never::Prod));
        assert_eq!(refusal("gate:release"), Some(Never::Prod));
        assert_eq!(refusal("gate:done"), Some(Never::Gate));
        assert_eq!(refusal("config:billing.plan"), Some(Never::Money));
        assert_eq!(refusal("secret:vault"), Some(Never::Secret));
        assert_eq!(refusal("config:hub.token"), Some(Never::Secret));
        assert_eq!(refusal("config:link.private"), Some(Never::Secret));
        assert_eq!(refusal("delete:search"), Some(Never::Delete));
        assert_eq!(refusal("config:legal.terms"), Some(Never::Legal));
        assert_eq!(refusal("config:merge.agent_repos"), Some(Never::Critical(Act::Merge)));
        assert_eq!(refusal("config:self.name"), Some(Never::Critical(Act::OwnerIdentity)));
        assert_eq!(refusal("setting:decide.critical_only"), Some(Never::Setting));
        for s in ["config:gh", "config:gh.owner", "config:team.share", "config:decide.critical_only", "config:gh.repos"]
        {
            assert_eq!(refusal(s), Some(Never::Unlisted), "{s}");
        }
        assert_eq!(refusal("config:gh.repos@acme"), None);
        assert_eq!(refusal("config:guard.min_disk_gb"), None);
    }

    #[test]
    fn a_disk_floor_law_only_raises_the_floor() {
        let to = |now: f64, to: f64| Touch { number: Some((now, to)), ..touch(DISK_FLOOR, false, None) };
        assert!(Kind::DiskFloor.covers(&[to(10.0, 12.0)]));
        assert!(Kind::DiskFloor.covers(&[to(3.0, 5.0)]), "up to the lowest floor");
        assert!(!Kind::DiskFloor.covers(&[to(10.0, 8.0)]), "never lower");
        assert!(!Kind::DiskFloor.covers(&[to(10.0, 3.0)]), "never lower, nor under the lowest");
        assert!(!Kind::DiskFloor.covers(&[to(10.0, 10.0)]), "the same is no raise");
        assert!(!Kind::DiskFloor.covers(&[to(2.0, 4.0)]), "never under the lowest floor");
        assert!(Kind::DiskFloor.covers(&[to(10.0, HIGHEST_FLOOR)]), "up to the highest floor");
        for wild in [HIGHEST_FLOOR + 1.0, 1e308, f64::INFINITY, f64::NAN] {
            assert!(!Kind::DiskFloor.covers(&[to(10.0, wild)]), "never a floor no disk meets: {wild}");
        }
        assert!(!Kind::DiskFloor.covers(&[touch(DISK_FLOOR, false, None)]), "a value that isn't a number");
        assert_eq!(Kind::of_change(&[to(10.0, 3.0)]), Some(Kind::DiskFloor), "a lowering is still that kind of ask");
    }

    #[test]
    fn no_listed_kind_covers_a_critical_key() {
        for key in ["gh.repos.weft", DISK_FLOOR] {
            assert!(!Act::of_key(key).critical(), "{key}");
            assert_eq!(never_key(key), None, "{key}");
        }
    }

    #[test]
    fn a_repo_law_covers_new_lines_of_its_owner_only() {
        let acme = Kind::Repos("acme".into());
        assert!(acme.covers(&[touch("gh.repos.weft", true, Some("Acme"))]));
        assert!(!acme.covers(&[touch("gh.repos.weft", true, Some("other"))]), "another owner's repo");
        assert!(!acme.covers(&[touch("gh.repos.weft", false, Some("acme"))]), "a changed line is no addition");
        assert!(!acme.covers(&[touch("gh.owner", false, None)]));
        assert!(!acme.covers(&[]));
        assert_eq!(Kind::of_change(&[touch("gh.repos.a", true, Some("acme"))]), Some(acme.clone()));
        let mixed = [touch("gh.repos.a", true, Some("acme")), touch("gh.repos.b", true, Some("other"))];
        assert_eq!(Kind::of_change(&mixed), None, "two owners at once are no one kind");
        assert_eq!(Kind::of_change(&[touch(DISK_FLOOR, false, None)]), Some(Kind::DiskFloor));
        assert_eq!(Kind::of_change(&[touch("gh.owner", false, None)]), None);
    }
}
