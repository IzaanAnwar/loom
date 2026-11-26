//! The team board (CER-561): outcomes people assign to people, with status rolled up only from the facts laptops
//! share (a child item's stage, which each laptop derives from its PR, merge commit, CI, the QA deploy holding the
//! merge, the prod tag holding it and owner answers), never from a typed state. An outcome closes only when every
//! child is in prod. Per person: what they build, what waits in the QA queue (with its age) and what waits on the
//! owner; per repo: what merged and isn't in prod yet.

use std::collections::BTreeMap;

use serde::Serialize;

use super::model::*;
use crate::clock::Ts;
use crate::domain::model::Stage;
use crate::error::Result;
use crate::store::hub::HubStore;

/// The fact a laptop sends when one of its items under a team outcome changes stage.
pub const ITEM_STAGE: &str = "item.stage";
/// A decision asked or answered (ids and times only).
pub const DECISION_ASKED: &str = "decision.asked";
pub const DECISION_ANSWERED: &str = "decision.answered";

/// One laptop item under an outcome, as its latest stage fact says.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Child {
    pub person_id: String,
    pub work_id: String,
    pub repo: Option<String>,
    pub stage: Stage,
    pub since: Ts,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub prs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OutcomeView {
    #[serde(flatten)]
    pub outcome: Outcome,
    /// Rolled up from the children's facts; `planned` with no child yet.
    pub stage: Stage,
    pub children: Vec<Child>,
    /// Decisions asked under it that no answer fact closed.
    pub waiting_on_owner: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct QaWait {
    pub outcome_id: String,
    pub person_id: String,
    pub work_id: String,
    pub repo: Option<String>,
    pub stage: Stage,
    pub age_secs: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Lane {
    pub person_id: String,
    pub building: Vec<String>,
    pub qa_queue: Vec<String>,
    pub waiting_on_owner: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RepoRelease {
    pub repo: String,
    /// Children merged (on QA or verified) and not in prod, oldest first.
    pub waiting: Vec<QaWait>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TeamBoard {
    pub at: Ts,
    pub outcomes: Vec<OutcomeView>,
    pub lanes: Vec<Lane>,
    pub qa_queue: Vec<QaWait>,
    pub releases: Vec<RepoRelease>,
    pub reservations: Vec<Reservation>,
}

/// The children of an outcome from its facts: the newest stage fact per laptop item.
pub fn children(facts: &[Fact]) -> Vec<Child> {
    let mut by: BTreeMap<(String, String), Child> = BTreeMap::new();
    for f in facts.iter().filter(|f| f.kind == ITEM_STAGE) {
        let (Some(work), Some(stage)) =
            (f.work_id.clone(), f.data.get("stage").and_then(|s| s.as_str()).and_then(|s| s.parse::<Stage>().ok()))
        else {
            continue;
        };
        let since = f.data.get("since").and_then(|s| s.as_str()).and_then(|s| s.parse().ok()).unwrap_or(f.at);
        let prs: Vec<String> = f
            .data
            .get("prs")
            .and_then(|p| p.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        let key = (f.person_id.clone(), work.clone());
        if by.get(&key).is_some_and(|c| c.since > since) {
            continue;
        }
        by.insert(key, Child { person_id: f.person_id.clone(), work_id: work, repo: f.repo.clone(), stage, since, prs });
    }
    by.into_values().collect()
}

/// An outcome's stage from its children: the least advanced live child; planned with none. Shipped (in prod) only
/// when every live child is in prod.
pub fn rolled_up(children: &[Child]) -> Stage {
    let live: Vec<Stage> = children.iter().map(|c| c.stage).filter(|s| *s != Stage::Cancelled).collect();
    match live.iter().min() {
        None => Stage::Planned,
        Some(least) if live.iter().all(|s| *s == Stage::Planned) => *least,
        Some(_) if live.contains(&Stage::Planned) => Stage::Building,
        Some(least) => *least,
    }
}

fn open_decisions(facts: &[Fact]) -> Vec<String> {
    let mut open: BTreeMap<String, ()> = BTreeMap::new();
    for f in facts {
        let Some(id) = f.data.get("decision").and_then(|d| d.as_str()) else { continue };
        match f.kind.as_str() {
            DECISION_ASKED => {
                open.insert(id.to_string(), ());
            }
            DECISION_ANSWERED => {
                open.remove(id);
            }
            _ => {}
        }
    }
    open.into_keys().collect()
}

/// Closes an outcome whose every live child is in prod (at the time the last of them got there, as its fact says),
/// and reopens one that gained a child not in prod; the rows that changed.
pub fn settle(db: &dyn HubStore, ids: &[String], now: Ts) -> Result<Vec<Outcome>> {
    let mut changed = Vec::new();
    for id in ids {
        let Some(mut o) = db.outcome(id)? else { continue };
        let kids = children(&db.facts_of_outcome(id)?);
        let shipped = !kids.is_empty() && rolled_up(&kids) == Stage::InProd;
        let last = kids.iter().filter(|c| c.stage == Stage::InProd).map(|c| c.since).max().unwrap_or(now);
        let closed = match (shipped, o.closed_at) {
            (true, None) => Some(last.max(o.created_at)),
            (false, Some(_)) => None,
            (_, c) => c,
        };
        if closed != o.closed_at {
            o.closed_at = closed;
            db.update_outcome(&o)?;
            changed.push(o);
        }
    }
    Ok(changed)
}

/// The team board at `now`: open outcomes and those closed in the last 14 days.
pub fn board(db: &dyn HubStore, now: Ts) -> Result<TeamBoard> {
    let outcomes = db.outcomes(now.minus(std::time::Duration::from_secs(14 * 86_400)))?;
    let mut views = Vec::new();
    let mut lanes: BTreeMap<String, Lane> = BTreeMap::new();
    let mut qa = Vec::new();
    for o in outcomes {
        let facts = db.facts_of_outcome(&o.id)?;
        let kids = children(&facts);
        let waiting = open_decisions(&facts);
        if let Some(a) = &o.assignee_id {
            let lane = lanes.entry(a.clone()).or_insert_with(|| Lane { person_id: a.clone(), ..Default::default() });
            if !waiting.is_empty() {
                lane.waiting_on_owner.push(o.id.clone());
            }
        }
        for c in &kids {
            let lane = lanes
                .entry(c.person_id.clone())
                .or_insert_with(|| Lane { person_id: c.person_id.clone(), ..Default::default() });
            match c.stage {
                Stage::Planned | Stage::Building | Stage::InPr => lane.building.push(format!("{}/{}", o.id, c.work_id)),
                Stage::Merged | Stage::OnQa => {
                    lane.qa_queue.push(format!("{}/{}", o.id, c.work_id));
                    qa.push(QaWait {
                        outcome_id: o.id.clone(),
                        person_id: c.person_id.clone(),
                        work_id: c.work_id.clone(),
                        repo: c.repo.clone(),
                        stage: c.stage,
                        age_secs: now.secs_since(c.since),
                    });
                }
                _ => {}
            }
        }
        views.push(OutcomeView { stage: rolled_up(&kids), waiting_on_owner: waiting.len() as u32, children: kids, outcome: o });
    }
    qa.sort_by(|a, b| b.age_secs.cmp(&a.age_secs));
    let mut releases: BTreeMap<String, Vec<QaWait>> = BTreeMap::new();
    for v in &views {
        for c in v.children.iter().filter(|c| matches!(c.stage, Stage::Merged | Stage::OnQa | Stage::QaVerified)) {
            releases.entry(c.repo.clone().unwrap_or_else(|| "(no repo)".into())).or_default().push(QaWait {
                outcome_id: v.outcome.id.clone(),
                person_id: c.person_id.clone(),
                work_id: c.work_id.clone(),
                repo: c.repo.clone(),
                stage: c.stage,
                age_secs: now.secs_since(c.since),
            });
        }
    }
    let releases = releases
        .into_iter()
        .map(|(repo, mut waiting)| {
            waiting.sort_by(|a, b| b.age_secs.cmp(&a.age_secs));
            RepoRelease { repo, waiting }
        })
        .collect();
    Ok(TeamBoard {
        at: now,
        outcomes: views,
        lanes: lanes.into_values().collect(),
        qa_queue: qa,
        releases,
        reservations: db.reservations(None)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn child(stage: Stage) -> Child {
        Child {
            person_id: "acme-ana".into(),
            work_id: "ENG-1".into(),
            repo: None,
            stage,
            since: "2026-11-01T00:00:00Z".parse().unwrap(),
            prs: vec![],
        }
    }

    #[test]
    fn an_outcome_ships_only_when_every_child_is_in_prod() {
        assert_eq!(rolled_up(&[]), Stage::Planned);
        assert_eq!(rolled_up(&[child(Stage::InProd), child(Stage::OnQa)]), Stage::OnQa);
        assert_eq!(rolled_up(&[child(Stage::InProd), child(Stage::Planned)]), Stage::Building);
        assert_eq!(rolled_up(&[child(Stage::InProd), child(Stage::Cancelled)]), Stage::InProd);
        assert_eq!(rolled_up(&[child(Stage::InProd), child(Stage::InProd)]), Stage::InProd);
    }
}
