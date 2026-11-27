//! Owner rules as data (v3): typed, scoped records of what the owner decided once, in the owner's own words. They
//! show in every brief, answer the owner questions they cover, and pass the gates they name once nothing fails.

use serde_json::{Value, json};

use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{Reader, Tx};

use super::cockpit::Question;
use super::{Ctx, emit};

#[derive(Clone, Debug, Default)]
pub struct NewRule {
    pub text: String,
    pub source: String,
    pub scope: String,
    pub when_words: Vec<String>,
    pub answer: Option<String>,
    pub gate: Option<GateFor>,
    /// Recorded as a proposal whoever adds it (a seed from memory files waits for the owner, line by line).
    pub proposed: bool,
}

fn check_scope(s: &str) -> Result<String> {
    let s = s.trim().to_lowercase();
    let ok = s == "all" || s == "loom" || s.strip_prefix("repo:").is_some_and(|r| !r.is_empty() && !r.contains(' '));
    if !ok {
        return Err(Error::usage(format!("a rule's scope is all, loom or repo:<key>, not {s:?}")));
    }
    Ok(s)
}

/// Records a rule. The owner's rule is in force at once; an agent's is proposed until the owner confirms it.
pub fn add(tx: &mut dyn Tx, ctx: &Ctx, n: &NewRule) -> Result<Rule> {
    let text = n.text.trim();
    let source = n.source.trim();
    if text.is_empty() || source.is_empty() {
        return Err(Error::usage("a rule needs its text and --source, the owner's words it comes from"));
    }
    if text.len() > 500 || source.len() > 2000 {
        return Err(Error::usage("a rule is at most 500 characters, its source at most 2000"));
    }
    for v in [text, source] {
        if let Some(what) = crate::domain::mask::credential_in(v) {
            return Err(Error::refused(format!("that looks like it carries a credential ({what}); a rule never does")));
        }
    }
    if n.answer.is_some() && n.when_words.is_empty() {
        return Err(Error::usage("--answer needs --when words, so the rule answers only the questions it covers"));
    }
    let scope = check_scope(if n.scope.is_empty() { "all" } else { &n.scope })?;
    let words: Vec<String> = n.when_words.iter().map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()).collect();
    if let Some(same) = tx.rules(false)?.into_iter().find(|r| r.scope == scope && same_text(&r.text, text)) {
        return Err(Error::refused(format!("{} already says this: \"{}\"", same.id, same.text)));
    }
    let owner = (ctx.is_human() || ctx.on_behalf_of.is_some()) && !n.proposed;
    let r = Rule {
        id: String::new(),
        status: if owner { RuleStatus::Active } else { RuleStatus::Proposed },
        scope,
        text: text.into(),
        source: source.into(),
        when_words: words,
        answer: n.answer.as_deref().map(str::trim).filter(|a| !a.is_empty()).map(str::to_string),
        gate: n.gate,
        added_by: ctx.actor.id.clone(),
        added_session: ctx.session_id.clone(),
        added_at: ctx.now,
        confirmed_by: owner.then(|| ctx.actor.id.clone()),
        confirmed_at: owner.then_some(ctx.now),
        retired_at: None,
        retired_why: None,
    };
    let r = tx.put_rule(&r)?;
    emit(tx, ctx, ctx.event(ty::RULE_ADDED).subject(r.id.clone()).data(serde_json::to_value(&r)?))?;
    Ok(r)
}

fn same_text(a: &str, b: &str) -> bool {
    let norm = |t: &str| t.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
    norm(a) == norm(b)
}

fn need(r: &dyn Reader, id: &str) -> Result<Rule> {
    let id = id.trim().to_uppercase();
    r.rules(true)?.into_iter().find(|r| r.id == id).ok_or_else(|| Error::not_found("rule", &id))
}

/// The owner puts an agent's proposed rule in force.
pub fn confirm(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<Rule> {
    let ctx =
        ctx.as_owner("only the owner confirms a rule: the board's Rules page, or `loom rule confirm` in a terminal")?;
    let mut r = need(&*tx, id)?;
    if r.status != RuleStatus::Proposed {
        return Err(Error::refused(format!("{} is {}, not proposed", r.id, r.status)));
    }
    r.status = RuleStatus::Active;
    r.confirmed_by = Some(ctx.actor.id.clone());
    r.confirmed_at = Some(ctx.now);
    let r = tx.put_rule(&r)?;
    emit(tx, &ctx, ctx.event(ty::RULE_CONFIRMED).subject(r.id.clone()))?;
    Ok(r)
}

/// Retires a rule, with why. The owner retires any rule; an agent only a proposal it made itself.
pub fn retire(tx: &mut dyn Tx, ctx: &Ctx, id: &str, why: &str) -> Result<Rule> {
    let mut r = need(&*tx, id)?;
    let ctx = if r.status == RuleStatus::Proposed && r.added_by == ctx.actor.id && r.added_session == ctx.session_id {
        ctx.clone()
    } else {
        ctx.as_owner("only the owner retires a rule in force")?
    };
    if r.status == RuleStatus::Retired {
        return Ok(r);
    }
    if why.trim().is_empty() {
        return Err(Error::usage("say why the rule no longer holds: --why \"...\""));
    }
    r.status = RuleStatus::Retired;
    r.retired_at = Some(ctx.now);
    r.retired_why = Some(why.trim().into());
    let r = tx.put_rule(&r)?;
    emit(tx, &ctx, ctx.event(ty::RULE_RETIRED).subject(r.id.clone()).data(json!({"why": why.trim()})))?;
    Ok(r)
}

pub fn list(r: &dyn Reader, retired: bool) -> Result<Vec<Rule>> {
    r.rules(retired)
}

/// Whether a rule's scope covers a repo key (None: no repo known, which only `all` covers). CER-584: a `loom` rule
/// covers loom's own repo (`loom_repo`); it read an unregistered setting and so never matched anything.
pub fn covers(r: &dyn Reader, cfg: &crate::config::Config, rule: &Rule, repo: Option<&str>) -> Result<bool> {
    Ok(covers_with(&loom_repo(r, cfg)?, rule, repo))
}

/// `covers` with loom's repo already looked up (`loom_repo`), for a loop over rules.
pub fn covers_with(loom: &[String], rule: &Rule, repo: Option<&str>) -> bool {
    match rule.scope.as_str() {
        "all" => true,
        "loom" => repo.is_some_and(|want| loom.iter().any(|l| l.eq_ignore_ascii_case(want))),
        s => s.strip_prefix("repo:").zip(repo).is_some_and(|(want, r)| want.eq_ignore_ascii_case(r)),
    }
}

/// The names loom's own repo goes by (its `[gh.repos]` key and its name): the `rules.loom_repo` setting, else the
/// repo of loom's latest install record (`release installed` writes owner/name). Empty when neither is known.
pub fn loom_repo(r: &dyn Reader, cfg: &crate::config::Config) -> Result<Vec<String>> {
    let set = super::settings::get(r, cfg, "rules.loom_repo")?;
    if !set.trim().is_empty() {
        return Ok(vec![set.trim().to_string()]);
    }
    let q = crate::store::EventQuery {
        kinds: vec![ty::INSTALL_RECORDED.into()],
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    let full = r.events(&q)?.first().and_then(|e| e.data.get("repo").and_then(Value::as_str).map(str::to_string));
    let Some(full) = full else { return Ok(Vec::new()) };
    let name = full.rsplit('/').next().unwrap_or(&full).to_string();
    let mut out = vec![name.clone()];
    out.extend(cfg.gh.resolve(&name).map(|(key, _)| key).filter(|k| *k != name));
    Ok(out)
}

/// The rules in force for a repo, for a brief.
pub fn in_force(r: &dyn Reader, cfg: &crate::config::Config, repo: Option<&str>) -> Result<Vec<Rule>> {
    let loom = loom_repo(r, cfg)?;
    Ok(r.rules(false)?
        .into_iter()
        .filter(|x| x.status == RuleStatus::Active && covers_with(&loom, x, repo))
        .collect())
}

fn has_words(rule: &Rule, text: &str) -> bool {
    let text = text.to_lowercase();
    !rule.when_words.is_empty() && rule.when_words.iter().all(|w| text.contains(w.as_str()))
}

/// The active rule that answers this question, and the option it picks: every `when` word in the question, an
/// answer that is one of its options (a question without options takes the answer as written).
pub fn answering(r: &dyn Reader, ctx: &Ctx, q: &Question, work: Option<&str>) -> Result<Option<(Rule, String)>> {
    let rules = r.rules(false)?;
    if rules.is_empty() {
        return Ok(None);
    }
    let repo = work.map(|w| r.work(w)).transpose()?.flatten().and_then(|w| w.repo);
    let text = format!("{} {}", q.header.as_deref().unwrap_or(""), q.question);
    let options: Vec<String> = q.options.iter().map(|(l, _)| l.clone()).collect();
    let loom = loom_repo(r, ctx.cfg)?;
    for rule in
        rules.into_iter().filter(|x| x.status == RuleStatus::Active && covers_with(&loom, x, repo.as_deref()))
    {
        let Some(answer) = rule.answer.clone() else { continue };
        if !has_words(&rule, &text) {
            continue;
        }
        if options.is_empty() {
            return Ok(Some((rule, answer)));
        }
        if let Some(o) = options.iter().find(|o| super::decide::same_answer_to(&options, o, &answer)) {
            return Ok(Some((rule, o.clone())));
        }
    }
    Ok(None)
}

/// Answers `d` in the rule's name: provenance says which rule, never the owner.
pub fn answer_by(tx: &mut dyn Tx, ctx: &Ctx, d: &Decision, rule: &Rule, answer: &str) -> Result<Decision> {
    let from = AnswerFrom {
        via: AnswerVia::Rule,
        actor: ACTOR.into(),
        session_id: ctx.session_id.clone(),
        handle: None,
        relayed: false,
        context: Some(format!("{}: {}", rule.id, rule.text)),
        head: None,
        replaced: None,
        reason: None,
    };
    if tx.actor(ACTOR)?.is_none() {
        tx.upsert_actor(&actor())?;
    }
    let by = Ctx { actor: actor(), grant: None, on_behalf_of: None, ..ctx.clone() };
    let ev = by.event(ty::DECISION_ANSWERED).decision(&d.id).work(d.work_id.as_deref());
    emit(tx, &by, ev.outcome("ok").data(json!({"answer": answer, "from": from, "rule": rule.id})))?;
    super::need_decision(&*tx, &d.id)
}

pub const ACTOR: &str = "service:rules";

fn actor() -> Actor {
    Actor {
        id: ACTOR.into(),
        kind: ActorKind::Service,
        name: Some("Owner rules".into()),
        gh_login: None,
        linear_id: None,
        is_self: false,
    }
}

/// The active rule that passes an owner-only council check for this gate kind in this repo.
pub fn passing_gate(
    r: &dyn Reader,
    cfg: &crate::config::Config,
    gate: GateFor,
    repo: Option<&str>,
) -> Result<Option<Rule>> {
    let loom = loom_repo(r, cfg)?;
    Ok(r.rules(false)?
        .into_iter()
        .find(|x| x.status == RuleStatus::Active && x.gate == Some(gate) && covers_with(&loom, x, repo)))
}

/// One line for a brief.
pub fn line(r: &Rule) -> String {
    let mark = if r.status == RuleStatus::Proposed { " (proposed, not in force until the owner confirms)" } else { "" };
    format!("{} [{}] {}{mark}", r.id, r.scope, r.text)
}

/// Rules seeded from a memory index: one per `- [title](file) — rule` line, the line itself as the source, and
/// lines whose title repeats an earlier one dropped (the same rule written twice).
pub fn from_memory(md: &str) -> Vec<NewRule> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for line in md.lines().map(str::trim).filter(|l| l.starts_with("- [")) {
        let Some((title, rest)) = line[3..].split_once("](") else { continue };
        let Some((_, after)) = rest.split_once(')') else { continue };
        let body = after.trim_start_matches([' ', '—', '-', ':']).trim();
        let words = |t: &str| -> std::collections::BTreeSet<String> {
            t.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 3).map(str::to_string).collect()
        };
        let mine = words(&format!("{title} {body}"));
        let alike = |o: &NewRule| {
            let theirs = words(&o.text);
            let common = mine.intersection(&theirs).count() as f64;
            common / (mine.len().max(theirs.len()).max(1) as f64) >= 0.5
        };
        if body.is_empty() || !seen.insert(title.to_lowercase()) || out.iter().any(alike) {
            continue;
        }
        out.push(NewRule {
            text: format!("{title}: {body}"),
            source: line.to_string(),
            scope: "all".into(),
            proposed: true,
            ..Default::default()
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_memory_index_seeds_one_rule_per_title() {
        let md = "- [Merge freely](a.md) — merge reviewed PRs myself\n\
                  - [Overnight](b.md) — owner asleep: keep going\n\
                  - [Overnight](b.md) — owner asleep: keep going, research first\n\
                  - [UI gate self-approval](c.md) — approve UI gates myself if the 8-point rubric passes\n\
                  - [UI gate self-approve rubric](d.md) — self-approve own UI gates only if 8-point rubric passes\n\
                  not a rule\n";
        let rules = from_memory(md);
        assert_eq!(rules.len(), 3, "{:?}", rules.iter().map(|r| &r.text).collect::<Vec<_>>());
        assert_eq!(rules[0].text, "Merge freely: merge reviewed PRs myself");
        assert!(rules[1].source.starts_with("- [Overnight]"));
    }

    #[test]
    fn scopes_are_all_loom_or_a_repo() {
        assert_eq!(check_scope("Repo:App").unwrap(), "repo:app");
        assert!(check_scope("everything").is_err());
        assert!(check_scope("repo:").is_err());
    }
}
