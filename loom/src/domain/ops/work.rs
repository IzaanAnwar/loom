use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use crate::clock::Ts;
use crate::domain::derive;
use crate::domain::event::ty;
use crate::domain::input::{MoveRequest, PlanFile, WorkCreate, WorkEdit};
use crate::domain::item_key::{self, ItemKeys};
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, EventQuery, PrQuery, Reader, RunQuery, Tx, WorkQuery};

use super::{Ctx, capacity, emit, live_states, need_work};

const SIMILAR_AT: f64 = 0.5;
/// Done items leave the board after three days unless the owner asks for older ones.
const BOARD_DONE_FOR: std::time::Duration = std::time::Duration::from_secs(3 * 86_400);

pub fn create(tx: &mut dyn Tx, ctx: &Ctx, input: &WorkCreate) -> Result<WorkCreated> {
    create_as(tx, ctx, input, None)
}

/// A team outcome assigned to this laptop's person, kept here under the team board's id (`TEAM-12`) so its
/// agent tasks hang under it and its stage rolls up from them. Its local number is the hub's, negated: local
/// numbering (`max(num) + 1`) never meets it.
pub fn create_team(tx: &mut dyn Tx, ctx: &Ctx, input: &WorkCreate, id: &str, hub_num: i64) -> Result<WorkCreated> {
    if hub_num <= 0 || id.split_once('-').is_none_or(|(p, n)| p.is_empty() || n != hub_num.to_string()) {
        return Err(Error::usage(format!("{id} is not a team outcome id")));
    }
    if tx.work(id)?.is_some() {
        return Err(Error::usage(format!("{id} already exists")));
    }
    create_as(tx, ctx, input, Some((id.to_string(), -hub_num)))
}

fn create_as(tx: &mut dyn Tx, ctx: &Ctx, input: &WorkCreate, fixed: Option<(String, i64)>) -> Result<WorkCreated> {
    let title = input.title.trim();
    if title.is_empty() {
        return Err(Error::usage("a work item needs a title"));
    }
    let kind = input.kind.ok_or_else(|| Error::usage("a work item needs a type"))?;
    let state = input.state.unwrap_or(WorkState::Todo);
    if !matches!(state, WorkState::Backlog | WorkState::Todo) {
        return Err(Error::usage("a new work item starts in backlog or todo"));
    }
    if let (Some(src), Some(r)) = (input.ext_source, input.ext_ref.as_deref())
        && let Some(w) = tx.work_by_ext(src, r)?
    {
        return Err(Error::usage(format!("{src} {r} is already {}", w.id)));
    }
    let (id, num) = match fixed {
        Some(f) => f,
        None => new_work_id(tx, ctx, input)?,
    };
    // Stored as the items' created ids whichever label names them (`item_key::Labels`).
    let parent_id = input.parent_id.as_deref().map(|p| need_work(tx, p).map(|w| w.id)).transpose()?;
    let blocked_by = input.blocked_by.iter().map(|b| need_work(tx, b).map(|w| w.id)).collect::<Result<Vec<_>>>()?;
    let accountable = match (&input.accountable_id, input.unassigned) {
        (Some(_), true) => return Err(Error::usage("an item is accountable to someone or unassigned, not both")),
        (Some(a), false) => Some(a.clone()),
        (None, true) => None,
        (None, false) => Some(ctx.cfg.me.id.clone()),
    };
    if let Some(a) = &accountable {
        need_actor(tx, ctx, a)?;
    }
    let similar = similar(tx, title, None)?;
    let horizon = input.horizon.unwrap_or(Horizon::Next);
    let w = Work {
        id: id.clone(),
        title: title.to_string(),
        body_md: input.body_md.clone(),
        kind,
        repo: input.repo.clone(),
        areas: input.areas.clone(),
        priority: input.priority.unwrap_or(Priority::None),
        risk: input.risk.unwrap_or(Risk::Medium),
        parent_id,
        accountable_id: accountable,
        created_by: ctx.actor.id.clone(),
        created_at: ctx.now,
        ext_source: input.ext_source,
        ext_ref: input.ext_ref.clone(),
        state,
        state_since: None,
        stage: Stage::Planned,
        stage_since: None,
        stage_cause: None,
        overridden: false,
        block_note: None,
        blocked: false,
        blocked_reasons: vec![],
        exec_summary: ExecSummary::default(),
        released_in: None,
        horizon,
        plan_rank: None,
    };
    tx.insert_work(&w, num)?;
    tx.set_deps(&id, &blocked_by)?;
    tx.set_work_domains(&id, &input.domains)?;
    for p in &input.proofs {
        tx.add_proof(&id, p)?;
    }
    let mut ev = ctx
        .event(ty::WORK_CREATED)
        .work(Some(&id))
        .data(json!({"state": state, "title": w.title, "horizon": horizon, "accountable_id": w.accountable_id}));
    if ctx.notifies() {
        ev = ev.notify(None);
    }
    emit(tx, ctx, ev)?;
    Ok(WorkCreated { work: need_work(tx, &id)?, similar })
}

/// A Linear import keeps its id; everything else takes its repo's key (`item_key::key_for_repo`) and the next number
/// under it that no item's id or label ever held. `num` is the creation order across keys.
fn new_work_id(r: &dyn Reader, ctx: &Ctx, input: &WorkCreate) -> Result<(String, i64)> {
    let num = r.max_work_num()? + 1;
    if let (Some(ExtSource::Linear), Some(ext)) = (input.ext_source, input.ext_ref.as_deref()) {
        let id = ItemKeys::of(ctx.cfg)
            .parse(ext)
            .ok_or_else(|| Error::usage(format!("Linear ref {ext} is not <key>-<n> under a configured key")))?;
        super::team::refuse_hub_key(r, item_key::key_of(&id))?;
        if r.resolve_work_id(&id)?.is_some() {
            return Err(Error::usage(format!("{id} already names an item")));
        }
        return Ok((id, num));
    }
    let key = item_key::key_for_repo(ctx.cfg, input.repo.as_deref()).to_ascii_uppercase();
    super::team::refuse_hub_key(r, &key)?;
    Ok((format!("{key}-{}", r.max_item_number(&key)? + 1), num))
}

fn need_actor(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<()> {
    if tx.actor(id)?.is_some() {
        return Ok(());
    }
    if id == ctx.cfg.me.id {
        return tx.upsert_actor(&super::self_actor(ctx.cfg));
    }
    // A plan assigns work to the configured team, who may have no actor yet (no synced PR).
    if let Some(m) = ctx.cfg.team.members.iter().find(|m| m.id == id) {
        return tx.upsert_actor(&Actor {
            id: m.id.clone(),
            kind: ActorKind::Human,
            name: m.name.clone(),
            gh_login: m.gh_login.clone(),
            linear_id: None,
            is_self: false,
        });
    }
    Err(Error::usage(format!("no actor {id}")))
}

fn tokens(s: &str) -> BTreeSet<String> {
    s.split(|c: char| !c.is_alphanumeric()).filter(|t| t.len() >= 3).map(str::to_lowercase).collect()
}

/// Items whose title shares at least half its words with `title` (Jaccard): `work new`'s check when meaning search is
/// off. A scan of the titles, no index.
fn similar(r: &dyn Reader, title: &str, except: Option<&str>) -> Result<Vec<SimilarWork>> {
    let mine = tokens(title);
    if mine.is_empty() {
        return Ok(vec![]);
    }
    let mut out = Vec::new();
    for w in r.works(&WorkQuery::default())? {
        if Some(w.id.as_str()) == except {
            continue;
        }
        let theirs = tokens(&w.title);
        let union = mine.union(&theirs).count();
        let score = if union == 0 { 0.0 } else { mine.intersection(&theirs).count() as f64 / union as f64 };
        if score >= SIMILAR_AT {
            out.push(SimilarWork { id: w.id, title: w.title, state: w.state, score: (score * 100.0).round() / 100.0 });
        }
    }
    out.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.id.cmp(&b.id)));
    out.truncate(5);
    Ok(out)
}

pub fn edit(tx: &mut dyn Tx, ctx: &Ctx, id: &str, input: &WorkEdit) -> Result<Work> {
    let mut w = need_work(tx, id)?;
    let id = w.id.clone();
    let id = id.as_str();
    let previous = serde_json::to_value(&w)?;
    let old_parent = w.parent_id.clone();
    let mut fields = Vec::new();
    macro_rules! set {
        ($field:ident, $name:literal, $value:expr) => {
            if let Some(v) = $value {
                w.$field = v;
                fields.push($name);
            }
        };
    }
    set!(title, "title", input.title.clone().filter(|t| !t.trim().is_empty()));
    set!(body_md, "body_md", input.body_md.clone());
    set!(kind, "type", input.kind);
    set!(repo, "repo", cleared(&input.repo));
    set!(areas, "areas", input.areas.clone());
    set!(priority, "priority", input.priority);
    set!(risk, "risk", input.risk);
    let parent = match cleared(&input.parent_id) {
        Some(Some(p)) => Some(Some(need_work(tx, &p)?.id)),
        other => other,
    };
    if let Some(Some(p)) = &parent
        && p == id
    {
        return Err(Error::usage("a work item can't be its own parent"));
    }
    set!(parent_id, "parent_id", parent);
    let accountable = cleared(&input.accountable_id);
    if let Some(Some(a)) = &accountable {
        need_actor(tx, ctx, a)?;
    }
    set!(accountable_id, "accountable_id", accountable);
    tx.update_work(&w)?;
    if let Some(deps) = &input.blocked_by {
        let deps = deps.iter().map(|b| need_work(tx, b).map(|w| w.id)).collect::<Result<Vec<_>>>()?;
        for b in &deps {
            if b == id || reaches(tx, b, id)? {
                return Err(Error::usage(format!("{id} blocked by {b} would make a cycle")));
            }
        }
        tx.set_deps(id, &deps)?;
        fields.push("blocked_by");
    }
    if let Some(d) = &input.domains {
        tx.set_work_domains(id, d)?;
        fields.push("domains");
    }
    for p in &input.add_proofs {
        tx.add_proof(id, p)?;
    }
    if !input.add_proofs.is_empty() {
        fields.push("proofs");
    }
    if fields.is_empty() {
        return Ok(w);
    }
    let current = serde_json::to_value(&w)?;
    let mut data = json!({"fields": fields});
    let mut changes = serde_json::Map::new();
    for field in &fields {
        if let Some(new) = current.get(*field) {
            changes.insert((*field).into(), json!({"old": previous.get(*field), "new": new}));
        }
    }
    data["changes"] = changes.into();
    // The new words, so an edited title or body is searchable history.
    if fields.contains(&"title") {
        data["title"] = w.title.clone().into();
    }
    if fields.contains(&"body_md") {
        data["body_md"] = w.body_md.clone().into();
    }
    if fields.contains(&"accountable_id") {
        data["accountable_id"] = w.accountable_id.clone().into();
    }
    if fields.contains(&"parent_id")
        && let Some(p) = &old_parent
    {
        data["old_parent"] = p.as_str().into();
    }
    let mut ev = ctx.event(ty::WORK_EDITED).work(Some(id)).data(data);
    if ctx.notifies() {
        ev = ev.notify(None);
    }
    emit(tx, ctx, ev)?;
    need_work(tx, id)
}

/// An edit's clearable field: unchanged, cleared (null or blank), or set.
fn cleared(v: &Option<Option<String>>) -> Option<Option<String>> {
    v.as_ref().map(|v| v.as_ref().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
}

/// Whether `from` is (transitively) blocked by `target`.
fn reaches(r: &dyn Reader, from: &str, target: &str) -> Result<bool> {
    let mut seen = BTreeSet::new();
    let mut stack = vec![from.to_string()];
    while let Some(cur) = stack.pop() {
        if cur == target {
            return Ok(true);
        }
        if seen.insert(cur.clone()) {
            stack.extend(r.deps(&cur)?);
        }
    }
    Ok(false)
}

/// An owner's move that accepts whatever it moves to (imports replaying history, tests); see `move_with`.
pub fn move_to(tx: &mut dyn Tx, ctx: &Ctx, id: &str, to: WorkState) -> Result<Work> {
    let reason = if ctx.source == Source::Import { "imported" } else { "the owner's move" };
    move_with(tx, ctx, id, &MoveRequest { to, reason: Some(reason.to_string()), accept: true })
}

/// An owner's move wins until a later fact moves the item again, and carries who, from which session and why. An
/// agent may only move backlog ↔ todo, unless the owner granted full access; then it must say why. Done needs
/// evidence (a verified or shipped stage, or passing QA-verified evidence) unless the owner accepts it as done.
pub fn move_with(tx: &mut dyn Tx, ctx: &Ctx, id: &str, req: &MoveRequest) -> Result<Work> {
    let w = need_work(tx, id)?;
    let to = req.to;
    let reason = req.reason.as_deref().map(str::trim).filter(|r| !r.is_empty());
    let owner_ctx;
    let ctx = if ctx.is_human() || derive::agent_may_move(w.state, to) {
        ctx
    } else {
        let why = match to {
            WorkState::Done => {
                "Done comes from facts: its release reaching prod and passing its prod checks (`loom release verify \
                 REL-n`, D-642), or passing qa_verified evidence (`loom evidence add --kind qa_verified`)"
            }
            WorkState::Cancelled => "use loom work cancel --reason",
            _ => "it is derived from runs, PRs and evidence",
        };
        owner_ctx = ctx.as_owner(&format!("an agent can't move {id} from {} to {to}: {why}", w.state))?;
        if reason.is_none() {
            return Err(Error::usage(format!("say why an agent moves {id} to {to}: --reason")));
        }
        &owner_ctx
    };
    let accepted = to == WorkState::Done && !w.stage.is_terminal() && !has_passing_qa(tx, id)?;
    if accepted && req.accept && reason.is_none() {
        return Err(Error::usage(format!("say why {id} is accepted as done without evidence: --reason")));
    }
    if accepted && !req.accept {
        return Err(Error::refused(format!(
            "{id} has no evidence it is done (stage {}): record passing QA-verified evidence, or accept it as done              without evidence (`--accept --reason`, or Accept as done on the board)",
            w.stage
        )));
    }
    let mut data = json!({"from": w.state, "to": to, "stage": w.stage});
    if let Some(r) = reason {
        data["reason"] = r.into();
    }
    if accepted {
        data["accepted"] = true.into();
    }
    let mut ev = ctx.event(ty::WORK_MOVED).work(Some(id)).data(data);
    if ctx.notifies() {
        ev = ev.notify(None);
    }
    emit(tx, ctx, ev)?;
    need_work(tx, id)
}

fn has_passing_qa(r: &dyn Reader, id: &str) -> Result<bool> {
    let evidence = r.evidence(id)?;
    Ok(evidence.iter().rev().find(|e| e.kind == EvidenceKind::QaVerified).is_some_and(|e| e.ok))
}

pub fn block(tx: &mut dyn Tx, ctx: &Ctx, id: &str, reason: &str) -> Result<Work> {
    need_work(tx, id)?;
    let mut ev = ctx.event(ty::WORK_BLOCKED).work(Some(id)).data(json!({"reason": reason}));
    if ctx.notifies() {
        ev = ev.notify(None);
    }
    emit(tx, ctx, ev)?;
    need_work(tx, id)
}

pub fn unblock(tx: &mut dyn Tx, ctx: &Ctx, id: &str, reason: Option<&str>) -> Result<Work> {
    let w = need_work(tx, id)?;
    if w.block_note.is_none() {
        return Ok(w);
    }
    emit(tx, ctx, ctx.event(ty::WORK_UNBLOCKED).work(Some(id)).data(json!({"reason": reason})))?;
    need_work(tx, id)
}

pub fn cancel(tx: &mut dyn Tx, ctx: &Ctx, id: &str, reason: &str) -> Result<Work> {
    need_work(tx, id)?;
    let mut ev = ctx.event(ty::WORK_CANCELLED).work(Some(id)).data(json!({"reason": reason}));
    if ctx.notifies() {
        ev = ev.notify(None);
    }
    emit(tx, ctx, ev)?;
    need_work(tx, id)
}

pub fn comment(tx: &mut dyn Tx, ctx: &Ctx, id: &str, body_md: &str) -> Result<Comment> {
    super::comment::add(tx, ctx, id, body_md, false)
}

fn refs(r: &dyn Reader, ids: &[String]) -> Result<Vec<WorkRef>> {
    let mut out = Vec::new();
    for id in ids {
        if let Some(w) = r.work(id)? {
            out.push(WorkRef::from(&w));
        }
    }
    Ok(out)
}

pub fn show(r: &dyn Reader, id: &str) -> Result<WorkDetail> {
    let work = need_work(r, id)?;
    let id = work.id.clone();
    let id = id.as_str();
    let children: Vec<String> = r
        .works(&WorkQuery { parent_id: Some(id.to_string()), ..Default::default() })?
        .into_iter()
        .map(|w| w.id)
        .collect();
    let runs = r.runs(&RunQuery { work_id: Some(id.to_string()), ..Default::default() })?;
    let mut nodes = Vec::new();
    for run in &runs {
        let mut tail = r.events(&EventQuery {
            run_id: Some(run.id.clone()),
            newest_first: true,
            limit: Some(5),
            ..Default::default()
        })?;
        tail.reverse();
        nodes.push(RunNode { run: run.clone(), children: vec![], tail });
    }
    let mut events = r.events(&EventQuery {
        work_id: Some(id.to_string()),
        newest_first: true,
        limit: Some(30),
        ..Default::default()
    })?;
    events.reverse();
    Ok(WorkDetail {
        blocked_by: refs(r, &r.deps(id)?)?,
        blocks: refs(r, &r.dependents(id)?)?,
        children: refs(r, &children)?,
        domains: r.work_domains(id)?,
        proofs: r.proofs(id)?,
        runs: run_tree(nodes),
        evidence: r.evidence(id)?,
        decisions: r.decisions(&DecisionQuery { work_id: Some(id.to_string()), ..Default::default() })?,
        prs: r.prs(&PrQuery { work_id: Some(id.to_string()), ..Default::default() })?,
        comments: r.comments(id)?,
        events,
        standing: super::standing::plain(r, &work)?,
        proposed_prs: crate::gh::sync::proposed_links(r, Some(id))?,
        also_known_as: r.earlier_labels(id)?,
        work,
        matrix: None,
        next: None,
    })
}

/// Nests each run under its parent when the parent is in the set; the rest are roots.
fn run_tree(nodes: Vec<RunNode>) -> Vec<RunNode> {
    let ids: BTreeSet<String> = nodes.iter().map(|n| n.run.id.clone()).collect();
    let mut by_parent: BTreeMap<String, Vec<RunNode>> = BTreeMap::new();
    let mut roots = Vec::new();
    for n in nodes {
        match n.run.parent_run_id.clone().filter(|p| ids.contains(p)) {
            Some(p) => by_parent.entry(p).or_default().push(n),
            None => roots.push(n),
        }
    }
    fn attach(mut n: RunNode, by_parent: &mut BTreeMap<String, Vec<RunNode>>) -> RunNode {
        let kids = by_parent.remove(&n.run.id).unwrap_or_default();
        n.children = kids.into_iter().map(|k| attach(k, by_parent)).collect();
        n
    }
    roots.into_iter().map(|n| attach(n, &mut by_parent)).collect()
}

const FEW_CARDS: usize = 20;

pub fn list(r: &dyn Reader, q: &WorkQuery) -> Result<Vec<WorkCard>> {
    let mut claims: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for run in r.runs(&RunQuery { states: live_states(), ..Default::default() })? {
        if let Some(w) = &run.work_id {
            for d in &run.domains {
                claims.entry(d.clone()).or_default().insert(w.clone());
            }
        }
    }
    // The open decisions and the PRs are read once for every card, not once per card.
    let mut open_by: BTreeMap<String, Vec<Decision>> = BTreeMap::new();
    for d in r.decisions(&DecisionQuery { states: vec![DecisionState::Open], ..Default::default() })? {
        if let Some(w) = d.work_id.clone() {
            open_by.entry(w).or_default().push(d);
        }
    }
    let works = r.works(q)?;
    // Every PR once beats one read per card, except for a few cards.
    let all_prs = works.len() > FEW_CARDS;
    let mut prs_by: BTreeMap<String, Vec<Pr>> = BTreeMap::new();
    if all_prs {
        for p in r.prs(&PrQuery::default())? {
            let mut on: Vec<&String> = p.work_id.iter().chain(p.also_work.iter()).collect();
            on.dedup();
            for w in on {
                prs_by.entry(w.clone()).or_default().push(p.clone());
            }
        }
    }
    let mut out = Vec::new();
    for work in works {
        let proofs = r.proofs(&work.id)?;
        let open = open_by.remove(&work.id).unwrap_or_default();
        let full_prs = match all_prs {
            true => prs_by.remove(&work.id).unwrap_or_default(),
            false => r.prs(&PrQuery { work_id: Some(work.id.clone()), ..Default::default() })?,
        };
        let prs: Vec<PrChip> = full_prs
            .iter()
            .cloned()
            .map(|p| PrChip {
                url: p.url,
                number: p.number,
                state: p.state,
                ci: p.ci,
                review: p.review,
                review_rounds: p.review_rounds,
            })
            .collect();
        let conflicts = claims
            .iter()
            .filter(|(_, works)| works.contains(&work.id) && works.len() > 1)
            .map(|(d, _)| d.clone())
            .collect();
        let round = if work.stage == Stage::InPr {
            let open: Vec<&Pr> =
                full_prs.iter().filter(|p| matches!(p.state, PrState::Open | PrState::Draft)).collect();
            let first = open.iter().filter_map(|p| p.opened_at).min();
            let reviews = r
                .evidence(&work.id)?
                .iter()
                .filter(|e| e.kind == EvidenceKind::Review && first.is_none_or(|f| e.created_at >= f))
                .count() as u32;
            open.iter().map(|p| p.review_rounds).max().unwrap_or(0).max(reviews)
        } else {
            0
        };
        let carried_by = super::card_truth::carried_by(r, &work, &full_prs)?;
        out.push(WorkCard {
            round,
            unverified: super::standing::unverified(r, &work)?,
            paused: super::standing::paused(r, &work)?,
            frozen: work.stage_cause.as_ref().and_then(|c| c.imported),
            acted_at: None,
            proofs_done: proofs.iter().filter(|p| p.evidence_id.is_some()).count() as u32,
            proofs_total: proofs.len() as u32,
            decisions_open: open.len() as u32,
            gates_open: open.iter().filter(|d| d.gate_for.is_some()).count() as u32,
            gates_waiting: 0,
            prs,
            conflicts,
            owner: None,
            worked_by: Vec::new(),
            touched_at: None,
            stale: false,
            stale_hours: None,
            claimed_unproven: None,
            tests_weakened: None,
            pushed: Vec::new(),
            blocked_why: None,
            finish: super::card_truth::finish(r, &work)?,
            carried_by,
            last_fact: None,
            quiet: false,
            child_prs: Vec::new(),
            work,
        });
    }
    Ok(out)
}

/// `loom work find`: items holding any of the words, title words counting double, most first. `loom search` finds by
/// meaning across everything; this stays a plain scan that needs no index or server.
pub fn find(r: &dyn Reader, q: &str, limit: usize) -> Result<Vec<FindHit>> {
    let want = tokens(q);
    if want.is_empty() {
        return Ok(vec![]);
    }
    let mut scored = Vec::new();
    for w in r.works(&WorkQuery { with_body: true, ..Default::default() })? {
        let (title, body) = (tokens(&w.title), tokens(&w.body_md));
        let score: usize =
            want.iter().map(|t| 2 * usize::from(title.contains(t)) + usize::from(body.contains(t))).sum();
        if score > 0 {
            scored.push((score, w));
        }
    }
    let num = |id: &str| id.rsplit('-').next().and_then(|n| n.parse::<i64>().ok()).unwrap_or(0);
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| num(&b.1.id).cmp(&num(&a.1.id))));
    Ok(scored
        .into_iter()
        .take(limit)
        .map(|(_, w)| FindHit { id: w.id, title: w.title, state: w.state, repo: w.repo })
        .collect())
}

/// A plan item's `existing` child: it must already sit under `parent`, and only one item may stand for it.
fn existing_child(
    r: &dyn Reader,
    parent: &Work,
    key: &str,
    id: &str,
    taken: &BTreeMap<String, String>,
) -> Result<String> {
    let child = need_work(r, id).map_err(|_| Error::usage(format!("{key}: existing {id} is not a work item")))?;
    if child.parent_id.as_deref() != Some(parent.id.as_str()) {
        return Err(Error::usage(format!(
            "{key}: existing {id} is not a child of {p}; link it first with `loom work edit {id} --parent {p}`",
            p = parent.id
        )));
    }
    if taken.values().any(|v| *v == child.id) {
        return Err(Error::usage(format!("{key}: existing {id} is named by two plan items")));
    }
    Ok(child.id)
}

/// The children a plan would create under `parent`, with the ids they would get now.
pub(super) fn plan_items(r: &dyn Reader, ctx: &Ctx, parent: &Work, plan: &PlanFile) -> Result<Vec<PlanItem>> {
    if plan.items.is_empty() {
        return Err(Error::usage("the plan has no [[item]]"));
    }
    let mut ids = BTreeMap::new();
    // The number each key gives next, counted on as the plan's new items take them in order (as `create` will).
    let mut next: BTreeMap<&str, u64> = BTreeMap::new();
    for item in &plan.items {
        let id = match &item.existing {
            Some(id) => existing_child(r, parent, &item.key, id, &ids)?,
            None => {
                let key = item_key::key_for_repo(ctx.cfg, item.repo.as_deref().or(parent.repo.as_deref()));
                let n = match next.get(key) {
                    Some(n) => *n,
                    None => r.max_item_number(key)? + 1,
                };
                next.insert(key, n + 1);
                format!("{key}-{n}")
            }
        };
        if ids.insert(item.key.clone(), id).is_some() {
            return Err(Error::usage(format!("plan key {} is used twice", item.key)));
        }
    }
    let mut items = Vec::new();
    for item in &plan.items {
        let mut blocked_by = Vec::new();
        for b in &item.blocked_by {
            match ids.get(b) {
                Some(id) => blocked_by.push(id.clone()),
                None => {
                    let w = need_work(r, b).map_err(|_| {
                        Error::usage(format!("{}: blocked_by {b} is neither a plan key nor a work item", item.key))
                    })?;
                    blocked_by.push(w.id);
                }
            }
        }
        items.push(PlanItem {
            key: item.key.clone(),
            id: ids[&item.key].clone(),
            title: item.title.clone(),
            repo: item.repo.clone().or(parent.repo.clone()),
            kind: item.kind.unwrap_or(parent.kind),
            risk: item.risk.unwrap_or(Risk::Medium),
            priority: item.priority.unwrap_or(parent.priority),
            accountable_id: item.accountable.clone().or(parent.accountable_id.clone()),
            blocked_by,
            domains: item.domains.clone(),
            proofs: item.proofs.clone(),
            existing: item.existing.is_some(),
        });
    }
    Ok(items)
}

/// The active owner rule that approves plan decision `d` on `parent`: its answer is Approve, its scope covers the
/// parent's repo, and every one of its `when` words is in the decision's words. Only for a decision still open or
/// answered Approve, never one the owner answered otherwise.
fn approving_rule(r: &dyn Reader, ctx: &Ctx, d: &Decision, parent: &Work) -> Result<Option<Rule>> {
    if d.answer.as_deref().is_some_and(|a| !super::proposal::approves(a)) {
        return Ok(None);
    }
    let text = format!("{} {} {}", d.what, d.ask, parent.id).to_lowercase();
    let loom = super::rule::loom_repo(r, ctx.cfg)?;
    Ok(r.rules(false)?.into_iter().find(|x| {
        x.status == RuleStatus::Active
            && x.answer.as_deref().is_some_and(super::proposal::approves)
            && super::rule::covers_with(&loom, x, parent.repo.as_deref())
            && !x.when_words.is_empty()
            && x.when_words.iter().all(|w| text.contains(w.as_str()))
    }))
}

/// Whose act stands behind an answer to plan decision `d` on `parent`: the owner's (a person answered, or an agent
/// under the owner's grant), an owner rule that covers the plan, or nobody's. An agent relaying the owner's words is
/// nobody's: the owner confirms it with the board's Approve and create. `decompose` and the decision page
/// both ask this.
pub enum PlanApproval {
    Owner,
    Rule(Rule),
    Missing,
}

pub fn plan_approval(r: &dyn Reader, ctx: &Ctx, d: &Decision, parent: &Work) -> Result<PlanApproval> {
    let human = d
        .answered_by
        .as_deref()
        .map(|a| super::actor_for(r, a))
        .transpose()?
        .is_some_and(|a| a.kind == ActorKind::Human);
    if human || d.answered_grant.is_some() {
        return Ok(PlanApproval::Owner);
    }
    // An active owner rule whose answer is Approve and whose scope and words cover the plan stands for the
    // owner (R-n "plan approvals for this repo are the agents' call"); it is recorded as the approval's provenance.
    Ok(approving_rule(r, ctx, d, parent)?.map_or(PlanApproval::Missing, PlanApproval::Rule))
}

/// Whether plan decision `approval` already created its children under `parent_id`.
pub fn plan_applied(r: &dyn Reader, parent_id: &str, approval: &str) -> Result<bool> {
    let applied = r.events(&EventQuery {
        kinds: vec![ty::WORK_DECOMPOSED.to_string()],
        work_id: Some(parent_id.to_string()),
        ..Default::default()
    })?;
    Ok(applied.iter().any(|e| e.data.get("approved_by").and_then(|a| a.as_str()) == Some(approval)))
}

/// Dry run unless `approved_by` names an answered decision; then creates every child in this transaction. A
/// proposal decision carries its plan: `plan` may be left out, and one that differs from it is refused.
pub fn decompose(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    parent_id: &str,
    plan: Option<&PlanFile>,
    approved_by: Option<&str>,
) -> Result<Decomposition> {
    let parent = need_work(tx, parent_id)?;
    let stored = approved_by.map(|a| super::proposal::stored(tx, a)).transpose()?.flatten();
    let plan = match (&stored, plan) {
        (Some((p, sha)), given) => {
            if let Some(g) = given
                && super::proposal::sha256(g)? != *sha
            {
                return Err(Error::refused(format!(
                    "this plan file differs from the plan {} proposed; leave out --plan to create the approved one, \
                     or propose the new plan with --propose",
                    approved_by.unwrap_or_default()
                )));
            }
            p
        }
        (None, Some(p)) => p,
        (None, None) => {
            return Err(Error::usage("--plan plan.toml is needed: only a proposal's decision carries its plan"));
        }
    };
    let items = plan_items(tx, ctx, &parent, plan)?;
    let Some(approval) = approved_by else {
        return Ok(Decomposition { parent_id: parent_id.to_string(), applied: false, approved_by: None, items });
    };
    let d = super::need_decision(tx, approval)?;
    let by = plan_approval(tx, ctx, &d, &parent)?;
    if let PlanApproval::Rule(r) = &by
        && d.state == DecisionState::Open
    {
        super::rule::answer_by(tx, ctx, &d, r, super::proposal::APPROVE)?;
    }
    let rule = match &by {
        PlanApproval::Rule(r) => Some(r.id.clone()),
        _ => None,
    };
    let d = super::need_decision(tx, approval)?;
    if !matches!(d.state, DecisionState::Answered | DecisionState::Done) || matches!(by, PlanApproval::Missing) {
        return Err(Error::refused(format!(
            "{approval} is not answered by the owner yet: a relayed answer waits for the owner's own Approve and \
             create on its board page"
        )));
    }
    if d.work_id.as_deref() != Some(parent_id) {
        return Err(Error::refused(format!("{approval} is not a decision on {parent_id}")));
    }
    let approve = super::proposal::APPROVE;
    if stored.is_some() && !d.answer.as_deref().is_some_and(super::proposal::approves) {
        return Err(Error::refused(format!(
            "{approval} was answered {:?}, not {approve}: change the plan and propose it again",
            d.answer.as_deref().unwrap_or_default()
        )));
    }
    if plan_applied(tx, parent_id, approval)? {
        return Err(Error::refused(format!("{approval} is already applied: its children exist under {parent_id}")));
    }
    for (item, plan_item) in items.iter().zip(&plan.items).filter(|(i, _)| !i.existing) {
        let created = create(
            tx,
            ctx,
            &WorkCreate {
                title: item.title.clone(),
                body_md: plan_item.body.clone(),
                kind: Some(item.kind),
                repo: item.repo.clone(),
                areas: plan_item.areas.clone(),
                priority: Some(item.priority),
                risk: Some(item.risk),
                parent_id: Some(parent_id.to_string()),
                accountable_id: item.accountable_id.clone(),
                state: Some(WorkState::Todo),
                // The owner approved the plan, so its children are planned where the parent is.
                horizon: Some(parent.horizon),
                blocked_by: vec![],
                domains: item.domains.clone(),
                proofs: item.proofs.clone(),
                ..Default::default()
            },
        )?;
        if created.work.id != item.id {
            return Err(Error::internal(format!("planned {} but created {}", item.id, created.work.id)));
        }
    }
    for item in &items {
        if !item.blocked_by.is_empty() {
            tx.set_deps(&item.id, &item.blocked_by)?;
            super::project::refresh_work(tx, &item.id)?;
        }
    }
    let children: Vec<&str> = items.iter().filter(|i| !i.existing).map(|i| i.id.as_str()).collect();
    emit(
        tx,
        ctx,
        ctx.event(ty::WORK_DECOMPOSED)
            .work(Some(parent_id))
            .data(json!({"children": children, "approved_by": approval, "rule": rule})),
    )?;
    Ok(Decomposition {
        parent_id: parent_id.to_string(),
        applied: true,
        approved_by: Some(approval.to_string()),
        items,
    })
}

/// `/api/board`. The Done column holds items done since `done_since`, by default the last 3 days.
pub fn board(r: &dyn Reader, ctx: &Ctx, done_since: Option<Ts>) -> Result<Board> {
    let working = working(r, ctx)?;
    board_with(r, ctx, done_since, working)
}

/// Who works on each item now, from the session cards' facts: an item in hand shows as active before any PR. LOOM-574:
/// `loom serve` reads it beside the rest of the board (`board_with`), on a read connection of its own.
pub fn working(r: &dyn Reader, ctx: &Ctx) -> Result<BTreeMap<String, Vec<String>>> {
    Ok(working_of(&super::cards::cards(r, ctx)?))
}

/// `working` from cards already read.
pub fn working_of(cards: &[super::cards::Card]) -> BTreeMap<String, Vec<String>> {
    let mut working: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for s in cards.iter().filter(|s| s.status == "working" || s.status == "waiting") {
        for (handle, item) in std::iter::once((s.handle.clone(), s.item.as_ref().map(|w| w.id.clone())))
            .chain(s.subs.iter().map(|x| (x.handle.clone(), x.item.as_ref().map(|w| w.id.clone()))))
        {
            if let Some(id) = item {
                let v = working.entry(id).or_default();
                if !v.contains(&handle) {
                    v.push(handle);
                }
            }
        }
    }
    working
}

/// Puts `working` (from `working`) on a board read without it.
pub fn set_working(board: &mut Board, mut working: BTreeMap<String, Vec<String>>) {
    for col in &mut board.columns {
        for c in &mut col.cards {
            if let Some(w) = working.remove(&c.work.id) {
                c.worked_by = w;
            }
        }
    }
}

/// The board with `working` (from `working`) already read.
pub fn board_with(
    r: &dyn Reader,
    ctx: &Ctx,
    done_since: Option<Ts>,
    mut working: BTreeMap<String, Vec<String>>,
) -> Result<Board> {
    let since = done_since.unwrap_or_else(|| ctx.now.minus(BOARD_DONE_FOR));
    let shown = [WorkState::Backlog, WorkState::Todo, WorkState::InProgress, WorkState::InReview, WorkState::Done];
    let q = WorkQuery {
        states: shown.to_vec(),
        horizons: vec![Horizon::Now],
        done_since: Some(since),
        ..Default::default()
    };
    let touched = r.work_touched()?;
    let fact_seqs = r.work_fact_seqs()?;
    let acted = r.work_acted()?;
    let truth = super::truth::Truth::read(r)?;
    // Only items with a claim or a test weakening on record are checked, read once by kind.
    let flagged = super::claim_check::flagged_items(r)?;
    let mut cards = Vec::new();
    for mut c in list(r, &q)? {
        c.stale_hours = truth.stale.get(&c.work.id).copied();
        if flagged.contains(&c.work.id) {
            (c.claimed_unproven, c.tests_weakened) = super::claim_check::flags(r, ctx.cfg, &c.work.id)?;
        }
        c.pushed = pushed(r, &c)?;
        c.touched_at = touched.get(&c.work.id).copied();
        c.worked_by = working.remove(&c.work.id).unwrap_or_default();
        set_acted(&mut c, &acted);
        if c.work.state == WorkState::Backlog && !super::plan::on_board(r, ctx, &c)? {
            continue;
        }
        c.owner = super::claim::owner(r, ctx.now, ClaimKind::Work, &c.work.id)?;
        c.blocked_why = super::standing::blocked_why(r, ctx.cfg, ctx.now, &c.work)?;
        // The item's last fact is read once per card, for its words and the pause alike; LOOM-572:
        // found by the `work_activity` rollup's seq, one row read instead of a walk of the item's log.
        let last = match fact_seqs.get(&c.work.id) {
            Some(seq) => r.event(*seq)?,
            None => None,
        };
        c.last_fact = last.as_ref().and_then(super::card_truth::fact_of);
        let running = c.work.exec_summary.counts.keys().any(|s| s.is_live());
        c.quiet = super::truth::is_quiet(&c.work, c.last_fact.as_ref().map(|f| f.at), running, ctx.now);
        // Building with nothing running and no fact for two days reads as paused, not "Building".
        c.paused = c.paused || super::standing::quiet_since(ctx.now, &c.work, last.as_ref().map(|e| e.ts));
        cards.push(c);
    }
    // A child's PR shows on its parent too, so a grouped PR links every item it carries. Apart
    // from the parent's own PRs, so nothing counts one PR twice (once on the child, once on its parent).
    let children_prs: Vec<(String, Vec<PrChip>)> =
        cards.iter().filter_map(|c| c.work.parent_id.clone().map(|p| (p, c.prs.clone()))).collect();
    for (parent, prs) in children_prs {
        if let Some(p) = cards.iter_mut().find(|c| c.work.id == parent) {
            for pr in prs {
                if !p.prs.iter().chain(&p.child_prs).any(|x| x.url == pr.url) {
                    p.child_prs.push(pr);
                }
            }
        }
    }
    let columns = shown
        .iter()
        .map(|&state| BoardColumn { state, cards: cards.iter().filter(|c| c.work.state == state).cloned().collect() })
        .collect();
    let team_prs = r
        .prs(&PrQuery { states: vec![PrState::Open, PrState::Draft], ..Default::default() })?
        .into_iter()
        .filter(|p| p.author_id.as_deref() != Some(ctx.cfg.me.id.as_str()))
        .map(Pr::listed)
        .collect();
    let open = r.decisions(&DecisionQuery { states: vec![DecisionState::Open], ..Default::default() })?;
    Ok(Board {
        seq: r.last_seq()?,
        columns,
        team_prs,
        gh_synced_at: r.prs_synced_at()?,
        needs_you: open,
        waiting_on_review: 0,
        capacity: capacity::compute(r, ctx)?,
        sync: Some(crate::gh::pipeline::SyncHealth::read(r)?),
    })
}

/// The card's last real act, and whether an imported state still has nothing behind it.
/// The item's pushed branches no PR carries yet, newest first.
fn pushed(r: &dyn Reader, c: &WorkCard) -> Result<Vec<PushedBranch>> {
    let q =
        |kind: &str| EventQuery { kinds: vec![kind.into()], work_id: Some(c.work.id.clone()), ..Default::default() };
    let pushes = r.events(&q(ty::GIT_PUSH))?;
    if pushes.is_empty() {
        return Ok(Vec::new());
    }
    let commits = r.events(&q(ty::GIT_COMMIT))?.len() as u32;
    let mut out: Vec<PushedBranch> = Vec::new();
    for e in pushes.into_iter().rev() {
        let Some(b) = e.subject.clone() else { continue };
        if out.iter().any(|x| x.branch == b)
            || !r.prs(&PrQuery { branch: Some(b.clone()), ..Default::default() })?.is_empty()
        {
            continue;
        }
        let repo = e.data.get("repo").and_then(|v| v.as_str()).map(str::to_string);
        out.push(PushedBranch { branch: b, repo, at: e.ts, commits });
    }
    Ok(out)
}

pub fn set_acted(c: &mut WorkCard, acted: &BTreeMap<String, (i64, Ts)>) {
    let last = acted.get(&c.work.id).copied();
    c.acted_at = last.map(|(_, at)| at);
    if let (Some(cause), Some((seq, _))) = (&c.work.stage_cause, last)
        && seq > cause.seq
    {
        c.frozen = None;
    }
}

/// The items `id` is ordered after (`work order --after`), oldest first: the latest `work.ordered` holds them all
/// in `held` (one written before the set holds its one `after`).
pub fn ordered_after(r: &dyn Reader, id: &str) -> Result<Vec<String>> {
    let evs = r.events(&EventQuery {
        kinds: vec![ty::WORK_ORDERED.to_string()],
        work_id: Some(id.to_string()),
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    })?;
    let Some(data) = evs.first().map(|e| &e.data) else { return Ok(Vec::new()) };
    let strings = |v: &Value| v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect());
    Ok(match data.get("held").and_then(strings) {
        Some(held) => held,
        None => data.get("after").and_then(|a| a.as_str()).map(str::to_string).into_iter().collect(),
    })
}

/// Holds `id` until `after` merges too ("hold until X"): a dependency that clears at merge, not at ship. Holds add
/// up; None clears them all.
pub fn order(tx: &mut dyn Tx, ctx: &Ctx, id: &str, after: Option<&str>) -> Result<Work> {
    let id = need_work(tx, id)?.id;
    let id = id.as_str();
    let after = after.map(|a| need_work(tx, a).map(|w| w.id)).transpose()?;
    let current = ordered_after(tx, id)?;
    let mut deps = tx.deps(id)?;
    let held = match after.as_deref() {
        Some(a) => {
            if a == id || reaches(tx, a, id)? {
                return Err(Error::usage(format!("{id} after {a} would make a cycle")));
            }
            if current.iter().any(|c| c == a) {
                return need_work(tx, id);
            }
            if !deps.iter().any(|d| d == a) {
                deps.push(a.to_string());
            }
            current.iter().cloned().chain([a.to_string()]).collect()
        }
        None if current.is_empty() => return need_work(tx, id),
        None => {
            deps.retain(|d| !current.contains(d));
            Vec::new()
        }
    };
    tx.set_deps(id, &deps)?;
    emit(tx, ctx, ctx.event(ty::WORK_ORDERED).work(Some(id)).data(json!({"after": after, "held": held})))?;
    super::project::refresh_work(tx, id)?;
    need_work(tx, id)
}
