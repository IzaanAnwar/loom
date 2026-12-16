use std::collections::BTreeSet;

use super::*;

/// A GitHub repository, optionally narrowed to a single pull request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReviewTarget {
    repo: String,
    number: Option<u64>,
}

impl ReviewTarget {
    pub fn parse(value: &str) -> Option<Self> {
        let (repo, number) = match value.split_once('#') {
            Some((repo, n)) => (repo, Some(n.parse::<u64>().ok().filter(|n| *n > 0)?)),
            None => (value, None),
        };
        let (owner, name) = repo.split_once('/')?;
        let valid = |part: &str, extra: &str| {
            !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || extra.as_bytes().contains(&b))
        };
        (valid(owner, "-") && valid(name, "-._") && !matches!(name, "." | ".."))
            .then(|| Self { repo: repo.to_ascii_lowercase(), number })
    }
}

fn target_session(sessions: &[Session], who: &str) -> Result<String> {
    if let Some(session) = sessions.iter().find(|s| s.id == who) {
        return Ok(session.id.clone());
    }
    let mut matching = sessions.iter().filter(|s| s.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(who)));
    match (matching.next(), matching.next()) {
        (Some(s), None) => Ok(s.id.clone()),
        (Some(_), Some(_)) => Err(Error::usage(format!("more than one session is named {who:?}; use its id"))),
        (None, _) => Err(Error::not_found("live session", who)),
    }
}

fn approved(decision: &Decision) -> bool {
    matches!(decision.state, DecisionState::Answered | DecisionState::Done)
        && decision.answer.as_deref().is_some_and(super::super::proposal::approves)
}

pub fn set_pr_review(tx: &mut dyn Tx, ctx: &Ctx, id: &str, who: &[String], target: &str) -> Result<Scope> {
    let review_target = ReviewTarget::parse(target).ok_or_else(|| Error::usage("use owner/repo or owner/repo#123"))?;
    if !approved(&need_decision(tx, id)?) {
        return Err(Error::refused("a PR review scope needs an approved decision"));
    }
    if who.is_empty() || who.iter().any(|w| w == "*") {
        return Err(Error::usage("use --who with the name or id of a live session"));
    }
    let live = tx.live_sessions()?;
    let sessions = who.iter().map(|w| target_session(&live, w)).collect::<Result<Vec<_>>>()?;
    let grant = ReviewGrant { target: review_target, sessions };
    save(tx, ctx, id, who, &format!("review or comment on {target}"), Some(grant))
}

/// A `Kind: reviewer` run reviews the PRs of the item it was started for: that run, on `repo#number`, needs no
/// owner grant.
pub fn reviewer_run_covers(r: &dyn Reader, run_id: &str, repo: &str, number: u64) -> Result<bool> {
    let Some(run) = r.run(run_id)? else { return Ok(false) };
    let Some(work) = run.work_id.filter(|_| run.kind == RunKind::Reviewer) else { return Ok(false) };
    let prs = r.prs(&crate::store::PrQuery { work_id: Some(work), ..Default::default() })?;
    Ok(prs.iter().any(|p| p.repo.eq_ignore_ascii_case(repo) && u64::try_from(p.number).is_ok_and(|n| n == number)))
}

pub fn permits_pr_review(r: &dyn Reader, session: &str, repo: &str, number: u64) -> Result<bool> {
    let events =
        r.events(&EventQuery { kinds: vec![DECISION_SCOPED.into()], newest_first: true, ..Default::default() })?;
    let mut seen = BTreeSet::new();
    for event in events {
        let Some(id) = event.decision_id.filter(|id| seen.insert(id.clone())) else { continue };
        let Some(grant) =
            event.data.get("pr_review").and_then(|v| serde_json::from_value::<ReviewGrant>(v.clone()).ok())
        else {
            continue;
        };
        if grant.sessions.iter().any(|s| s == session)
            && grant.target.repo.eq_ignore_ascii_case(repo)
            && grant.target.number.is_none_or(|n| n == number)
            && r.decision(&id)?.as_ref().is_some_and(approved)
        {
            return Ok(true);
        }
    }
    Ok(false)
}
