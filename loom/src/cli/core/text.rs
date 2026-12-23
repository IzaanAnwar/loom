//! Human-readable lines for the default (non `--json`) output.

use crate::domain::model::*;

pub fn work_line(w: &Work) -> String {
    line(w, false)
}

pub fn card_line(c: &WorkCard) -> String {
    line(&c.work, c.paused)
}

/// The item's stage, never its coarse state: an unverified prod item reads "in prod, QA unverified".
fn line(w: &Work, paused: bool) -> String {
    use crate::domain::ops::standing::{self, Standing};
    work_line_as(
        w,
        &Standing { stage: w.stage, paused, unverified: standing::waits_on_qa(w), ..Default::default() }.verdict(),
    )
}

/// The line with its standing's verdict for the stage (`work show`: a ✗ the stage claims past leads).
pub fn work_line_as(w: &Work, verdict: &str) -> String {
    let blocked = if w.blocked { " [blocked]" } else { "" };
    let over = if w.overridden { " (owner override)" } else { "" };
    let horizon = if w.horizon == Horizon::Now { String::new() } else { format!(" ({})", w.horizon) };
    format!("{:<8} {:<12} {}{horizon}{over}{blocked}", w.id, verdict, w.title)
}

pub fn run_line(r: &Run) -> String {
    let work = r.work_id.as_deref().unwrap_or("-");
    let branch = r.branch.as_deref().map(|b| format!(" {b}")).unwrap_or_default();
    format!("{} {:<8} {:<14} {:<8}{branch}", r.id, r.kind.as_str(), r.exec_state.as_str(), work)
}

pub fn decision_line(d: &Decision) -> String {
    let gate = d.gate_for.map(|g| format!(" [gate {g}]")).unwrap_or_default();
    let answer = d.answer.as_deref().map(|a| format!(" → {a}")).unwrap_or_default();
    let from =
        d.answer_from.as_ref().map(|f| format!(" ({})", crate::domain::ops::decide::describe(f))).unwrap_or_default();
    let unexplained = d.gate_for.is_some()
        && d.answer_from.as_ref().is_some_and(|f| f.via == AnswerVia::Session && f.context.is_none());
    let why = if unexplained { " [agent approval, no reason recorded]" } else { "" };
    format!("{:<6} {:<9} {}{gate}{answer}{from}{why}", d.id, d.state.as_str(), d.what)
}

/// The proof matrix as one line per cell, links after it.
pub fn matrix_lines(m: &crate::domain::ops::proof::Matrix) -> Vec<String> {
    let verdict = if m.ready { "ready to ship" } else { "not ready" };
    let mut t = vec![format!("proof matrix ({verdict}):")];
    for c in &m.cells {
        let links: Vec<&str> = c.links.iter().map(|l| l.url.as_str()).collect();
        let links = if links.is_empty() { String::new() } else { format!("  {}", links.join(" ")) };
        t.push(format!("  {:<3} {:<28} {}{links}", c.mark.symbol(), c.label, c.text));
    }
    for v in &m.council {
        t.extend(council_lines(v));
    }
    t
}

pub fn council_lines(v: &crate::domain::ops::council::Verdict) -> Vec<String> {
    use crate::domain::ops::council::{Mark, When};
    let when = if v.when == When::Merge { "merge" } else { "release" };
    let head = v.head.as_deref().map(|h| &h[..h.len().min(7)]).unwrap_or("-");
    let verdict = if v.passed {
        "passes"
    } else if v.needs_owner {
        "needs the owner"
    } else {
        "not yet"
    };
    let mut t = vec![format!("  council ({when}) {} at {head}: {verdict}", v.label)];
    for c in &v.checks {
        let mark = match c.mark {
            Mark::Pass => "✓",
            Mark::Fail => "✗",
            Mark::Owner => "owner",
        };
        t.push(format!("    {mark:<5} {:<22} {}", c.name, c.why));
        if let Some(fix) = c.fix.as_deref().filter(|_| c.mark == Mark::Fail) {
            t.push(format!("          to clear: {fix}"));
        }
    }
    t
}

pub fn lines<T>(items: &[T], f: fn(&T) -> String, empty: &str) -> String {
    if items.is_empty() { empty.to_string() } else { items.iter().map(f).collect::<Vec<_>>().join("\n") }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An agent's gate approval says why, or that it recorded no reason; the owner's needs neither.
    #[test]
    fn an_agent_gate_approval_without_a_reason_says_so() {
        let d = |via: &str, context: Option<&str>| -> Decision {
            serde_json::from_value(serde_json::json!({
                "id": "D-1", "kind": "approval", "what": "Merge gate: app#1 changes billing paths", "ask": "",
                "unblocks": "", "options": ["Approve"], "gate_for": "merge", "work_id": null, "run_id": null,
                "asked_by_session": null, "asked_by": "service:council", "opened_at": "2026-11-23T10:00:00Z",
                "state": "done", "answer": "Approve", "answered_by": "agent:main", "answered_at": null,
                "closed_at": null, "answer_from": {"via": via, "actor": "agent:main", "context": context}
            }))
            .unwrap()
        };
        assert!(decision_line(&d("session", None)).ends_with("[agent approval, no reason recorded]"));
        assert!(decision_line(&d("session", Some("owner rule R-3"))).ends_with("context owner rule R-3)"));
        assert!(!decision_line(&d("terminal", None)).contains("no reason"));
    }
}

/// `work rekey`: one line per move, then what stayed.
pub fn rekey(r: &crate::domain::ops::rekey::RekeyReport) -> String {
    let verb = if r.dry_run { "would move" } else { "moved" };
    let mut out: Vec<String> = r.moves.iter().map(|m| format!("{:<10} -> {:<10} {}", m.from, m.to, m.title)).collect();
    out.push(match r.moves.len() {
        0 => format!("nothing to move: no item named is outside {}", r.key),
        n => format!("{verb} {n} item{} to {}; each old id still names its item", if n == 1 { "" } else { "s" }, r.key),
    });
    if !r.unchanged.is_empty() {
        out.push(format!("already under {}: {}", r.key, r.unchanged.join(", ")));
    }
    out.join("\n")
}
