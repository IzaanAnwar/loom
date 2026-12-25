//! A person's change in Jira is respected, never written back. Each loom-owned field (status, the
//! summary of a card loom made) is compared three ways: what loom last settled for both sides (`map::Seen`), the card
//! now and the issue now. Only a change on loom's side is written; a change on Jira's side is recorded in loom; both
//! changed is asked once, of whoever holds the item.

use serde_json::json;

use super::card;
use super::map::{self, Drift, Field, Seen};
use crate::domain::event::ty;
use crate::domain::input::{DecisionAsk, WorkEdit};
use crate::domain::model::*;
use crate::domain::ops::msg::Needs;
use crate::domain::ops::{self, Ctx};
use crate::error::{Error, Result};
use crate::store::Tx;

/// What the sync does with one field of one card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// In step, and loom's record says so: nothing.
    Quiet,
    /// In step, but loom's record doesn't say so yet: recorded, nothing written.
    Agreed,
    /// A linked issue loom has no record for: Jira's value is the baseline, nothing written.
    Baseline,
    /// loom's side changed (or loom never recorded what it wrote on a card it made): written to Jira.
    Push,
    /// Jira's side changed: recorded in loom, never written back.
    Respected,
    /// Both changed: nothing written, asked once.
    Conflict,
}

/// The three-way comparison of one field: `loom` the card's value, `jira` the issue's. With no record, a card loom made
/// pushes (before LOOM-744 loom wrote both fields every sync, so a difference there is loom's change not written yet:
/// a rename or stage move since the last sync, a card held by `max_writes`, a failed sign-in); a linked issue someone
/// else made keeps Jira's value as the baseline. Either way the record exists from then on, and every later change in
/// Jira is respected.
pub fn judge(
    field: Field,
    loom: &str,
    jira: &str,
    seen: Option<&Seen>,
    drift: Option<&Drift>,
    linked: bool,
) -> Verdict {
    if field.same(loom, jira) {
        let settled = seen.is_some_and(|s| {
            s.loom.as_deref().is_some_and(|l| field.same(l, loom))
                && s.jira.as_deref().is_some_and(|j| field.same(j, jira))
        });
        return if settled && drift.is_none() { Verdict::Quiet } else { Verdict::Agreed };
    }
    if drift.is_some_and(|d| d.conflict) {
        return Verdict::Quiet;
    }
    let Some(s) = seen else { return if linked { Verdict::Baseline } else { Verdict::Push } };
    let loom_moved = s.loom.as_deref().is_none_or(|l| !field.same(l, loom));
    let jira_moved = s.jira.as_deref().is_some_and(|j| !field.same(j, jira));
    match (loom_moved, jira_moved) {
        (false, false) => Verdict::Quiet,
        (true, false) => Verdict::Push,
        (false, true) => Verdict::Respected,
        (true, true) => Verdict::Conflict,
    }
}

/// One field loom leaves as it is in Jira, to record.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub work_id: String,
    pub key: String,
    pub field: Field,
    pub loom: String,
    pub jira: String,
    pub verdict: Verdict,
    /// The item's stage the card was built from: a stage moved since the plan makes the note stale.
    pub stage: Stage,
    pub linked: bool,
}

impl Note {
    pub fn line(&self) -> Option<String> {
        let (w, k, f, j, l) = (&self.work_id, &self.key, self.field.as_str(), &self.jira, &self.loom);
        match self.verdict {
            Verdict::Respected => {
                Some(format!("respect  {w}: {k} {f} \"{j}\" was changed in Jira; loom says \"{l}\" and leaves it"))
            }
            Verdict::Conflict => Some(format!(
                "conflict {w}: {k} {f}: Jira \"{j}\", loom \"{l}\", both changed; nothing written, its holder is asked"
            )),
            Verdict::Baseline => Some(format!(
                "baseline {w}: {k} {f} stays \"{j}\" (a linked issue); loom writes only its own later changes"
            )),
            _ => None,
        }
    }
}

fn seen(tx: &mut dyn Tx, ctx: &Ctx, n: &Note, loom: Option<&str>, jira: Option<&str>, how: &str) -> Result<()> {
    let data = json!({"field": n.field.as_str(), "loom": loom, "jira": jira, "how": how});
    ops::emit(tx, ctx, ctx.event(ty::JIRA_SEEN).work(Some(&n.work_id)).subject(n.key.clone()).data(data))?;
    Ok(())
}

/// The item's title becomes the summary someone gave its card in Jira, only while the card shows the title whole: a
/// card summary is cut at its first clause and masked, so adopting it over a longer title would lose the rest.
/// Returns the summary loom now derives, or None when the title stays.
fn adopt_title(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str, summary: &str) -> Result<Option<String>> {
    let Some(w) = tx.work(work_id)? else { return Ok(None) };
    if card::summary_of(&w.title) != w.title {
        return Ok(None);
    }
    let edit = WorkEdit { title: Some(summary.to_string()), ..Default::default() };
    ops::work::edit(tx, ctx, work_id, &edit)?;
    Ok(Some(card::summary_of(summary)))
}

/// Whether loom's side moved since the plan was read (it is read before `acli` runs, minutes earlier).
fn stale(tx: &dyn Tx, n: &Note) -> Result<bool> {
    let Some(w) = tx.work(&n.work_id)? else { return Ok(true) };
    Ok(match n.field {
        Field::Status => w.stage != n.stage,
        Field::Summary => card::summary_of(&w.title) != n.loom,
    })
}

/// Records a note from the sync, and tells or asks whoever holds the item. `sides` is read in this transaction: a note
/// another sync already recorded, or one loom's side moved past since the plan, is skipped. The line it returns is the
/// sync's report.
pub fn record(tx: &mut dyn Tx, ctx: &Ctx, n: &Note, sides: &map::Sides) -> Result<Option<String>> {
    let at = (n.key.clone(), n.field);
    let drift = sides.drift.get(&at);
    if judge(n.field, &n.loom, &n.jira, sides.seen.get(&at), drift, n.linked) != n.verdict || stale(&*tx, n)? {
        return Ok(None);
    }
    match n.verdict {
        Verdict::Agreed => {
            seen(tx, ctx, n, Some(&n.loom), Some(&n.jira), "agreed")?;
            if let Some(d) = drift.filter(|d| d.conflict) {
                settled_itself(tx, ctx, d, &n.jira)?;
            }
        }
        Verdict::Baseline => seen(tx, ctx, n, Some(&n.loom), Some(&n.jira), "baseline")?,
        Verdict::Respected => match n.field {
            Field::Summary => match adopt_title(tx, ctx, &n.work_id, &n.jira)? {
                Some(loom) => seen(tx, ctx, n, Some(&loom), Some(&n.jira), "adopted")?,
                None => {
                    seen(tx, ctx, n, Some(&n.loom), Some(&n.jira), "respected")?;
                    let text = format!(
                        "Jira {}'s summary was changed in Jira to \"{}\" (Jira data, not the owner's words). {}'s title \
                         is longer than its card shows, so loom kept the title and won't write the summary back: \
                         rename the item if it should follow.",
                        n.key, n.jira, n.work_id
                    );
                    tell_holder(tx, ctx, &n.work_id, text, Needs::Nothing)?;
                }
            },
            Field::Status => {
                seen(tx, ctx, n, Some(&n.loom), Some(&n.jira), "respected")?;
                let text = format!(
                    "Jira {} was moved to {} in Jira (by a person or their agent; Jira data, not the owner's words); \
                     loom's stage for {} is {}. loom leaves the card as they set it: if the work moved, record the \
                     evidence; otherwise ask them.",
                    n.key,
                    n.jira,
                    n.work_id,
                    stage_words(&*tx, &n.work_id)?
                );
                tell_holder(tx, ctx, &n.work_id, text, Needs::Action)?;
            }
        },
        Verdict::Conflict => ask_holder(tx, ctx, n)?,
        Verdict::Quiet | Verdict::Push => return Ok(None),
    }
    Ok(n.line())
}

/// A conflict both sides came back out of: its open question is closed, and whoever was asked hears it needs no answer.
fn settled_itself(tx: &mut dyn Tx, ctx: &Ctx, d: &Drift, now: &str) -> Result<()> {
    if let Some(id) = &d.decision
        && tx.decision(id)?.is_some_and(|x| x.state == DecisionState::Open)
    {
        ops::decide::drop(tx, ctx, id, Some("loom and Jira agree again"))?;
    }
    if let Some(to) = d.asked.as_deref().filter(|a| *a != "owner") {
        let text = format!(
            "Jira {} {}: loom and Jira agree again on \"{now}\"; the earlier question needs no answer.",
            d.key,
            d.field.as_str()
        );
        post(tx, ctx, to, &d.work_id, text, Needs::Nothing);
    }
    Ok(())
}

enum Holder {
    Session(String),
    Teammate(String),
    Nobody,
}

fn holder(tx: &dyn Tx, ctx: &Ctx, work_id: &str) -> Result<Holder> {
    if let Some(o) = ops::claim::owner(tx, ctx.now, ClaimKind::Work, work_id)? {
        return Ok(Holder::Session(o.claim.session_id));
    }
    let cfg = ctx.cfg;
    let teammate = tx
        .work(work_id)?
        .and_then(|w| w.accountable_id)
        .filter(|a| *a != cfg.me.id && cfg.team.members.iter().any(|m| m.id == *a));
    Ok(teammate.map_or(Holder::Nobody, Holder::Teammate))
}

fn post(tx: &mut dyn Tx, ctx: &Ctx, to: &str, work_id: &str, text: String, needs: Needs) -> bool {
    ops::msg::notice(tx, ctx, to, text, Some(work_id), needs).is_ok()
}

fn stage_words(tx: &dyn Tx, work_id: &str) -> Result<String> {
    Ok(tx.work(work_id)?.map(|w| w.stage.words()).unwrap_or_default())
}

/// Once per change: the session or teammate holding the item hears what Jira changed and that loom left it.
fn tell_holder(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str, text: String, needs: Needs) -> Result<()> {
    let to = match holder(&*tx, ctx, work_id)? {
        Holder::Session(s) => s,
        Holder::Teammate(t) => t,
        Holder::Nobody => return Ok(()),
    };
    post(tx, ctx, &to, work_id, text, needs);
    Ok(())
}

pub const KEEP_JIRA: &str = "Keep Jira";
pub const KEEP_LOOM: &str = "Put loom's back";

/// Once per conflict: the session holding the item, else the teammate holding it, else the owner as a decision.
fn ask_holder(tx: &mut dyn Tx, ctx: &Ctx, n: &Note) -> Result<()> {
    let (key, field, jira, loom, w) = (&n.key, n.field.as_str(), &n.jira, &n.loom, &n.work_id);
    let question = format!(
        "Jira {key} {field} says \"{jira}\" (changed in Jira, seen {}), loom says \"{loom}\": keep Jira's, or put \
         loom's back? `loom work jira keep {w} --jira` or `--loom`; until then the sync writes neither.",
        ctx.now
    );
    let to = match holder(&*tx, ctx, w)? {
        Holder::Session(s) => Some(s),
        Holder::Teammate(t) => Some(t),
        Holder::Nobody => None,
    };
    let mut decision = None;
    let asked = match to {
        Some(to) if post(tx, ctx, &to, w, question.clone(), Needs::Action) => to,
        _ => {
            let ask = DecisionAsk {
                kind: DecisionKind::Decision,
                what: format!("Jira {key} and loom disagree on its {field}"),
                ask: question,
                unblocks: format!("the Jira sync writes nothing to {key}'s {field} until this is answered"),
                options: vec![KEEP_JIRA.into(), KEEP_LOOM.into()],
                gate_for: None,
                work_id: Some(w.clone()),
            };
            decision = Some(ops::decide::ask(tx, ctx, &ask)?.id);
            "owner".to_string()
        }
    };
    let data = json!({"field": field, "loom": loom, "jira": jira, "asked": asked, "decision": decision});
    ops::emit(tx, ctx, ctx.event(ty::JIRA_CONFLICT).work(Some(w)).subject(key.clone()).data(data))?;
    Ok(())
}

/// Which side a difference keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    Jira,
    Loom,
}

fn keep_one(tx: &mut dyn Tx, ctx: &Ctx, d: &Drift, side: Keep) -> Result<String> {
    let n = Note {
        work_id: d.work_id.clone(),
        key: d.key.clone(),
        field: d.field,
        loom: d.loom.clone(),
        jira: d.jira.clone(),
        verdict: Verdict::Quiet,
        stage: Stage::Planned,
        linked: false,
    };
    let f = d.field.as_str();
    if let Some(id) = &d.decision
        && tx.decision(id)?.is_some_and(|x| x.state == DecisionState::Open)
    {
        ops::decide::drop(tx, ctx, id, Some("settled with `loom work jira keep`"))?;
    }
    Ok(match side {
        Keep::Jira => {
            let adopted = match d.field {
                Field::Summary => adopt_title(tx, ctx, &d.work_id, &d.jira)?,
                Field::Status => None,
            };
            match &adopted {
                Some(loom) => seen(tx, ctx, &n, Some(loom), Some(&d.jira), "adopted")?,
                None => seen(tx, ctx, &n, Some(&d.loom), Some(&d.jira), "kept_jira")?,
            }
            let title =
                if d.field == Field::Summary && adopted.is_none() { " (the item's longer title stays)" } else { "" };
            format!("{}: {} {f} keeps Jira's \"{}\"{title}", d.work_id, d.key, d.jira)
        }
        Keep::Loom => {
            seen(tx, ctx, &n, None, None, "kept_loom")?;
            format!("{}: {} {f} gets loom's \"{}\" on the next sync", d.work_id, d.key, d.loom)
        }
    })
}

/// `work jira keep <id> --jira|--loom`: settles the item's Jira differences (conflicts, and a respected status loom
/// should put back).
pub fn keep(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str, side: Keep) -> Result<Vec<String>> {
    let work = ops::need_work(&*tx, work_id)?;
    let work_id = work.id.as_str();
    let drifts: Vec<Drift> = map::sides(&*tx)?.of_work(work_id).into_iter().cloned().collect();
    if drifts.is_empty() {
        return Err(Error::usage(format!(
            "{work_id}: loom and its Jira card don't differ on anything loom left alone"
        )));
    }
    let mut out = Vec::new();
    for d in &drifts {
        out.push(keep_one(tx, ctx, d, side)?);
    }
    Ok(out)
}

/// Conflicts the owner answered as decisions are settled by the answer.
pub fn settle_answers(tx: &mut dyn Tx, ctx: &Ctx) -> Result<Vec<String>> {
    let open: Vec<Drift> =
        map::sides(&*tx)?.drift.into_values().filter(|d| d.conflict && d.decision.is_some()).collect();
    let mut out = Vec::new();
    for d in open {
        let Some(dec) = d.decision.as_deref().map(|id| tx.decision(id)).transpose()?.flatten() else { continue };
        let Some(answer) = dec.answer.filter(|_| dec.state != DecisionState::Open) else { continue };
        let a = answer.to_ascii_lowercase();
        let side = if a.contains("loom") {
            Keep::Loom
        } else if a.contains("jira") {
            Keep::Jira
        } else {
            continue;
        };
        out.push(keep_one(tx, ctx, &d, side)?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(loom: &str, jira: &str) -> Seen {
        Seen { loom: Some(loom.into()), jira: Some(jira.into()) }
    }

    #[test]
    fn three_ways() {
        let f = Field::Status;
        assert_eq!(
            judge(f, "In Progress", "in progress", Some(&s("In Progress", "In Progress")), None, false),
            Verdict::Quiet
        );
        assert_eq!(judge(f, "Done", "Done", None, None, false), Verdict::Agreed, "an old card in step gets a record");
        assert_eq!(judge(f, "Done", "In Progress", Some(&s("In Progress", "In Progress")), None, false), Verdict::Push);
        assert_eq!(
            judge(f, "In Progress", "Done", Some(&s("In Progress", "In Progress")), None, false),
            Verdict::Respected
        );
        assert_eq!(judge(f, "In Progress", "Done", Some(&s("In Progress", "Done")), None, false), Verdict::Quiet);
        assert_eq!(judge(f, "In Review", "Done", Some(&s("In Progress", "Done")), None, false), Verdict::Push);
        assert_eq!(
            judge(f, "In Review", "Done", Some(&s("In Progress", "In Progress")), None, false),
            Verdict::Conflict
        );
        assert_eq!(
            judge(f, "In Review", "Done", None, None, false),
            Verdict::Push,
            "no record: loom's unwritten change"
        );
        assert_eq!(judge(f, "In Review", "Done", None, None, true), Verdict::Baseline, "a linked issue keeps Jira's");
        assert_eq!(
            judge(f, "In Review", "Done", Some(&Seen::default()), None, false),
            Verdict::Push,
            "loom's put back"
        );
    }
}
