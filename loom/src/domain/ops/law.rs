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

/// The kind of ask a law grants, as an ask records it (`law_kind`): `config:<key prefix>` for an agent's change of
/// loom config keys under that prefix, `setting:<key>` for one runtime setting, `gate:<gate>`, `secret:<what>` and
/// `delete:<what>` only so that they can be refused by name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Config(String),
    Setting(String),
    Gate(String),
    Secret(String),
    Delete(String),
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
        }
    }
}

impl Kind {
    pub fn parse(s: &str) -> Result<Kind> {
        let (class, what) = s.trim().split_once(':').ok_or_else(|| Error::usage(bad(s)))?;
        let what = what.trim().to_ascii_lowercase();
        if what.is_empty() || !what.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
            return Err(Error::usage(bad(s)));
        }
        Ok(match class {
            "config" => Kind::Config(what),
            "setting" => Kind::Setting(what),
            "gate" => Kind::Gate(what),
            "secret" => Kind::Secret(what),
            "delete" => Kind::Delete(what),
            _ => return Err(Error::usage(bad(s))),
        })
    }

    pub fn as_string(&self) -> String {
        match self {
            Kind::Config(k) => format!("config:{k}"),
            Kind::Setting(k) => format!("setting:{k}"),
            Kind::Gate(g) => format!("gate:{g}"),
            Kind::Secret(w) => format!("secret:{w}"),
            Kind::Delete(w) => format!("delete:{w}"),
        }
    }

    /// Why this kind can never be a law, if it can't.
    pub fn never(&self) -> Option<Never> {
        let key = match self {
            Kind::Gate(g) if matches!(g.as_str(), "prod" | "release") => return Some(Never::Prod),
            Kind::Gate(_) => return Some(Never::Gate),
            Kind::Secret(_) => return Some(Never::Secret),
            Kind::Delete(_) => return Some(Never::Delete),
            Kind::Config(k) | Kind::Setting(k) => k,
        };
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

    /// Whether this law's kind covers config key `key`: the key itself or under its prefix.
    pub fn covers_key(&self, key: &str) -> bool {
        let key = key.to_ascii_lowercase();
        match self {
            Kind::Config(p) => key == *p || key.starts_with(&format!("{p}.")),
            _ => false,
        }
    }

    pub fn label(&self) -> String {
        match self {
            Kind::Config(k) => format!("Agents may add or change loom config under [{k}]"),
            Kind::Setting(k) => format!("Agents may change the setting {k}"),
            other => other.as_string(),
        }
    }
}

fn bad(s: &str) -> String {
    format!("{s:?} is not a kind of ask: use config:<key prefix> or setting:<key>")
}

/// The kind of an agent's config change: every touched key under one `<table>.<name>` prefix (`gh.repos`).
pub fn config_kind(keys: &[&str]) -> Option<Kind> {
    let prefix = |k: &str| {
        let mut parts = k.split('.');
        Some(format!("{}.{}", parts.next()?, parts.next()?).to_ascii_lowercase())
    };
    let first = prefix(keys.first()?)?;
    keys.iter().all(|k| prefix(k).as_deref() == Some(first.as_str())).then_some(Kind::Config(first))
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
        let kind = Kind::parse(kind)?;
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

/// The standing law covering every one of `keys`, if one does.
pub fn covering(r: &dyn Reader, keys: &[&str]) -> Result<Option<Law>> {
    Ok(all(r)?
        .into_iter()
        .find(|l| l.revoked_at.is_none() && !keys.is_empty() && keys.iter().all(|k| l.kind.covers_key(k))))
}

/// A kind the owner may make a law, with the words his proof shows: refused for what can never be one.
pub fn proposal(kind: &str) -> Result<(Kind, String)> {
    let kind = Kind::parse(kind)?;
    if let Some(never) = kind.never() {
        return Err(Error::refused(format!("{} can't be a law: it is {}", kind.as_string(), never.words())));
    }
    let words =
        format!("Make it a law: {}. Agents act on it without asking; you get a receipt each time.", kind.label());
    Ok((kind, words))
}

/// The owner makes `kind` a law: refused for what can never be one, and a critical act, so his proof every time.
/// `answers` are the open asks of that kind the law settles now.
pub fn make(tx: &mut dyn Tx, ctx: &Ctx, kind: &str, answers: &[String]) -> Result<Law> {
    let (kind, words) = proposal(kind)?;
    if all(&*tx)?.iter().any(|l| l.revoked_at.is_none() && l.kind == kind) {
        return Err(Error::refused(format!("{} is a law already", kind.as_string())));
    }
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
    let data = json!({"kind": law.kind.as_string(), "what": what});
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

    #[test]
    fn a_kind_is_read_and_written_the_same() {
        for s in ["config:gh.repos", "setting:decide.critical_only", "gate:prod", "secret:vault", "delete:search"] {
            assert_eq!(Kind::parse(s).unwrap().as_string(), s);
        }
        assert!(Kind::parse("add the gh repos line").is_err(), "a kind is a key, never words");
        assert!(Kind::parse("config:gh repos").is_err());
    }

    #[test]
    fn each_never_class_is_refused() {
        let never = |s: &str| Kind::parse(s).unwrap().never();
        assert_eq!(never("gate:prod"), Some(Never::Prod));
        assert_eq!(never("gate:release"), Some(Never::Prod));
        assert_eq!(never("gate:done"), Some(Never::Gate));
        assert_eq!(never("config:billing.plan"), Some(Never::Money));
        assert_eq!(never("setting:stripe.mode"), Some(Never::Money));
        assert_eq!(never("secret:vault"), Some(Never::Secret));
        assert_eq!(never("config:link.private"), Some(Never::Secret));
        assert_eq!(never("config:hub.token"), Some(Never::Secret));
        assert_eq!(never("delete:search"), Some(Never::Delete));
        assert_eq!(never("config:legal.terms"), Some(Never::Legal));
        assert_eq!(never("config:app.license"), Some(Never::Legal));
        assert_eq!(never("config:merge.agent_repos"), Some(Never::Critical(Act::Merge)));
        assert_eq!(never("config:self.name"), Some(Never::Critical(Act::OwnerIdentity)));
        assert_eq!(never("config:gh.repos"), None);
        assert_eq!(never("config:guard.min_disk_gb"), None);
    }

    #[test]
    fn a_config_law_covers_its_prefix_only() {
        let k = Kind::parse("config:gh.repos").unwrap();
        assert!(k.covers_key("gh.repos.weft"));
        assert!(k.covers_key("GH.REPOS.weft"));
        assert!(!k.covers_key("gh.reposx.weft"));
        assert!(!k.covers_key("gh.owner"));
        assert_eq!(config_kind(&["gh.repos.a", "gh.repos.b"]), Some(k));
        assert_eq!(config_kind(&["gh.repos.a", "merge.agent_repos"]), None, "two kinds at once are no one kind");
    }
}
