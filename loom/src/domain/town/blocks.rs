//! Roadblocks: one derived model for what stops a resident. Each block is a pure function of loom's facts, names
//! who it stops and who holds its resource, points at the block its holder is in (`caused_by`), and is sized by
//! the resident-minutes it and everything downstream of it lose. A clear is an existing operation under its own
//! rules; the town adds no power, and a block closes only because its facts changed.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::letters::resident_id;
use super::view::*;
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::health::Facts;
use crate::domain::model::{DecisionState, ExecState, GateFor, Pr, PrState};
use crate::domain::ops::local_proof::{CiStart, ci_start, ran_steps, refused_to_start};
use crate::domain::ops::msg::Member;
use crate::domain::ops::room::{Room, Waiting};
use crate::domain::ops::{Ctx, law, lock, queue};
use crate::error::Result;
use crate::owner::Act;
use crate::store::{EventQuery, PrQuery, Reader};

/// The builder slots' roadblock in words: how many wait, and for what.
fn slot_title(b: &Builders, queued: usize) -> String {
    let wait = if queued == 1 { "1 builder waits".to_string() } else { format!("{queued} builders wait") };
    if b.limit == 0 {
        format!("{wait} for room on this machine · {} running", b.live)
    } else {
        format!("{wait} for a free slot · {} of {} in use", b.live, b.limit)
    }
}

/// The most builders the town may ask for in one clear.
const BUILDERS_MAX: u32 = 64;

/// What frees a builder: one more under the owner's ceiling when that ceiling is what's full; otherwise the machine
/// is full, and a ceiling would not help, so the queue opens.
fn slot_clear(b: &Builders) -> Clear {
    match b.ceiling {
        Some(c) if b.live >= c && c < BUILDERS_MAX => {
            let args = json!({"builders": c + 1, "why": "from the town: builders queued"});
            let effect = Some(format!("builders {} → {}", c, c + 1));
            clear("Allow one more builder", "capacity.set", args, Act::Ordinary, Clearer::Owner, effect)
        }
        _ => clear("Open the queue", "coord.get", json!({}), Act::Ordinary, Clearer::Owner, None),
    }
}

/// A refused claim stands as a block for this long unless it is taken again.
const HOLD_FOR: std::time::Duration = std::time::Duration::from_secs(15 * 60);

fn clear(label: &str, op: &str, args: serde_json::Value, act: Act, who: Clearer, effect: Option<String>) -> Clear {
    Clear { label: label.into(), op: op.into(), args, act: act.as_str().into(), proof: act.critical(), who, effect }
}

struct Draft {
    b: BlockView,
}

fn draft(id: &str, kind: BlockKind, title: String, since: Ts) -> Draft {
    Draft {
        b: BlockView {
            id: id.into(),
            kind,
            title,
            stops: Vec::new(),
            holder: None,
            caused_by: None,
            root: id.into(),
            since,
            severity: Severity::Stops,
            blast: Blast::default(),
            district: None,
            facts: Vec::new(),
            clears: Vec::new(),
        },
    }
}

/// Every block now, chained to its root and sized. `disk_since`: when free disk fell under the floor.
pub fn derive(
    r: &dyn Reader,
    ctx: &Ctx,
    room: &Room,
    st: &State,
    facts: Option<&Facts>,
    disk_since: Ts,
) -> Result<BTreeMap<String, BlockView>> {
    let mut out: BTreeMap<String, BlockView> = BTreeMap::new();
    let member_of = |session: &Option<String>, run: &Option<String>| -> Result<Option<String>> {
        let Some(s) = session else { return Ok(None) };
        let agent = match run {
            Some(run) => r.run(run)?.and_then(|x| x.agent_id),
            None => None,
        };
        Ok(Some(resident_id(&Member { session: s.clone(), agent })))
    };

    // Disk under the start floor: the storm.
    let free_gb = facts.and_then(|f| f.disk_free_bytes).map(|b| b as f64 / 1e9);
    let floor = ctx.cfg.guard.min_disk_gb;
    let waits = lock::queued(r, ctx.now)?;
    if let Some(gb) = free_gb.filter(|gb| *gb < floor) {
        let heavy: Vec<_> = waits.iter().filter(|(w, _, _)| w.domain == "heavy").collect();
        let mut d = draft("disk", BlockKind::Disk, String::new(), disk_since);
        for (w, _, _) in &heavy {
            d.b.stops.extend(member_of(&w.session_id, &w.run_id)?);
            d.b.since = d.b.since.min(w.queued_at);
        }
        d.b.title = format!("Builders wait for disk · {gb:.1} GB free · {} waiting", d.b.stops.len());
        d.b.severity = if d.b.stops.is_empty() { Severity::Slows } else { Severity::Stops };
        d.b.clears.push(clear(
            "Open settings: the start floor",
            "settings.get",
            json!({}),
            Act::Ordinary,
            Clearer::Owner,
            Some(format!("heavy runs start under {floor} GB free; `loom clean` frees the build output of merged work")),
        ));
        out.insert(d.b.id.clone(), d.b);
    }

    // A lease queue: everyone queued behind its holder.
    let mut domains: BTreeSet<String> = waits.iter().map(|(w, _, _)| w.domain.clone()).collect();
    domains.retain(|d| !d.is_empty());
    let locks = r.locks()?;
    for domain in domains {
        let id = format!("lock:{domain}");
        let mut d = draft(&id, BlockKind::Lock, String::new(), ctx.now);
        for (w, _, _) in waits.iter().filter(|(w, _, _)| w.domain == domain) {
            d.b.stops.extend(member_of(&w.session_id, &w.run_id)?);
            d.b.since = d.b.since.min(w.queued_at);
        }
        // A domain with slots holds them as `heavy#2`: the oldest holder stands for the queue.
        let slot = |l: &&crate::domain::model::Lock| l.domain == domain || l.domain.starts_with(&format!("{domain}#"));
        if let Some(l) = locks.iter().filter(slot).min_by_key(|l| l.acquired_at) {
            let run = match &l.run_id {
                Some(id) => r.run(id)?,
                None => None,
            };
            d.b.holder = run.as_ref().and_then(|x| member_of(&x.session_id, &Some(x.id.clone())).ok().flatten());
        }
        if domain == "heavy" && out.contains_key("disk") {
            d.b.caused_by = Some("disk".into());
        }
        let releasing = domain.starts_with("release:");
        d.b.title = format!("{} wait for the {domain} lock", d.b.stops.len());
        if releasing {
            d.b.clears.push(clear(
                "Open the release queue",
                "coord.get",
                json!({}),
                Act::Ordinary,
                Clearer::Owner,
                None,
            ));
        }
        out.insert(id, d.b);
    }

    // Builder slots: starts queued for a free slot.
    let queued = queue::queued(r, ctx)?;
    if !queued.is_empty() {
        let mut d = draft("slot:builders", BlockKind::Slot, String::new(), ctx.now);
        for run in &queued {
            if let Some(s) = &run.session_id {
                d.b.stops.push(resident_id(&Member::main(s)));
            }
            d.b.since = d.b.since.min(run.started_at);
        }
        let b = &st.hall.builders;
        d.b.title = slot_title(b, queued.len());
        // Live builders stuck behind the heavy lock hold their slots: the slot block is that lock's.
        if out.get("lock:heavy").is_some_and(|l| {
            l.stops.iter().any(|x| st.residents.get(x).is_some_and(|v| v.role.as_deref() == Some("builder")))
        }) {
            d.b.caused_by = Some("lock:heavy".into());
        }
        d.b.clears.push(slot_clear(b));
        out.insert(d.b.id.clone(), d.b);
    }

    // Waiting on the owner: an ask or a gate a resident blocks on now.
    let mut asks: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for m in &room.members {
        for w in &m.waiting {
            if let Waiting::Owner(id) = w {
                let who = resident_id(&Member { session: m.session_id.clone(), agent: m.agent_id.clone() });
                asks.entry(id.clone()).or_default().push(who);
            }
        }
    }
    for (id, stops) in asks {
        let Some(dec) = r.decision(&id)?.filter(|d| d.state == DecisionState::Open) else { continue };
        let (kind, act) = match dec.gate_for {
            Some(g) => (BlockKind::Gate, Act::of_gate(Some(g))),
            None => (BlockKind::Ask, Act::Ordinary),
        };
        let key = format!("{}:{id}", if kind == BlockKind::Gate { "gate" } else { "ask" });
        let mut d = draft(&key, kind, format!("{id} waits on you: {}", super::bubble(&dec.what)), dec.opened_at);
        d.b.stops = stops;
        d.b.holder = Some("owner".into());
        let label = match dec.gate_for {
            Some(GateFor::Prod | GateFor::Release) => format!("Answer {id} (a release: Touch ID every time)"),
            _ => format!("Answer {id}"),
        };
        d.b.clears.push(clear(&label, "decision.card", json!({"id": id}), act, Clearer::Owner, None));
        // an ask of a kind a law may cover offers that law: this ask and the next ones of its kind need no answer
        if let Some(kind) = law::kind_of(r, &id)? {
            let args = json!({"kind": kind.as_string(), "from": [id]});
            let law = clear("Make it a law", "town.law.make", args, Act::Grant, Clearer::Owner, Some(kind.label()));
            d.b.clears.push(law);
        }
        out.insert(key, d.b);
    }

    // CI GitHub refused to start, per repo, while it still refuses: a job that ran in the repo since a refusal, on
    // any PR, merged ones included, means GitHub starts jobs again, and that PR only needs its checks re-run.
    let prs = r.prs(&PrQuery {
        states: vec![PrState::Draft, PrState::Open, PrState::Merged, PrState::Closed],
        ..Default::default()
    })?;
    for (repo, stopped) in ci_stopped(&prs) {
        let id = format!("ci:{repo}");
        let numbers: Vec<String> = stopped.prs.iter().map(|n| format!("#{n}")).collect();
        let title = format!("CI stopped in {repo}: GitHub refused to start the jobs of {}", numbers.join(", "));
        let mut d = draft(&id, BlockKind::Ci, title, stopped.since);
        d.b.stops = st
            .residents
            .values()
            .filter(|v| v.work.is_some() && stopped.work.contains(v.work.as_deref().unwrap_or_default()))
            .map(|v| v.id.clone())
            .collect();
        d.b.severity = Severity::Slows;
        d.b.district = Some(repo);
        d.b.clears.push(clear(
            "Open the PRs",
            "coord.get",
            json!({}),
            Act::Ordinary,
            Clearer::Anyone,
            Some("billing is GitHub's; a merge on local proof is the owner's merge act".into()),
        ));
        out.insert(id, d.b);
    }

    // A file another session holds: an edit refused for a rival's hold in the last 15 minutes.
    let q = EventQuery {
        kinds: vec![ty::CLAIM_REFUSED.into()],
        since: Some(ctx.now.minus(HOLD_FOR)),
        ..Default::default()
    };
    for e in r.events(&q)? {
        if e.data.get("reason").and_then(serde_json::Value::as_str) != Some("conflict") {
            continue;
        }
        let Some(subject) = e.subject.clone() else { continue };
        let path = e.data.get("path").and_then(serde_json::Value::as_str).unwrap_or(&subject).to_string();
        let theirs = &e.data["theirs"];
        let holder = theirs.get("session").and_then(serde_json::Value::as_str).map(|s| resident_id(&Member::main(s)));
        let id = format!("hold:{subject}");
        let d = out.entry(id.clone()).or_insert_with(|| {
            let mut d = draft(&id, BlockKind::Hold, format!("{path} is held"), e.ts).b;
            d.severity = Severity::Slows;
            if let Some(h) = &holder {
                d.clears.push(clear(
                    "Ask the holder",
                    "town.say",
                    json!({"to": h, "text": format!("may I edit {path}? It is held for you")}),
                    Act::Ordinary,
                    Clearer::Anyone,
                    None,
                ));
            }
            d.holder = holder;
            d
        });
        d.facts.push(e.seq);
        if let Some(who) = member_of(&e.session_id, &e.run_id)?
            && !d.stops.contains(&who)
        {
            d.stops.push(who);
        }
    }

    // A session at its usage limit: its run stalled on a usage-limit error.
    for v in st.residents.values().filter(|v| v.kind == ResidentKind::Session) {
        let sid = v.id.trim_start_matches("s_");
        let q = EventQuery {
            session_id: Some(sid.to_string()),
            kinds: vec![ty::RUN_ERROR.into()],
            newest_first: true,
            limit: Some(1),
            ..Default::default()
        };
        let Some(e) = r.events(&q)?.pop() else { continue };
        let usage = e.data.get("kind").and_then(serde_json::Value::as_str) == Some("usage_limit");
        let stalled = match &e.run_id {
            Some(run) => r.run(run)?.is_some_and(|x| x.exec_state == ExecState::Stalled),
            None => false,
        };
        if usage && stalled {
            let id = format!("limit:{}", v.id);
            let msg = e.data.get("message").and_then(serde_json::Value::as_str).unwrap_or("usage limit");
            let mut d = draft(&id, BlockKind::Limit, format!("{} is limited · {}", v.name, super::bubble(msg)), e.ts);
            d.b.stops = vec![v.id.clone()];
            d.b.facts = vec![e.seq];
            out.insert(id, d.b);
        }
    }

    for b in out.values_mut() {
        b.district = b.district.clone().or_else(|| district_of(st, &b.stops));
    }
    chain(&mut out, st);
    Ok(out)
}

/// The district all of a block's residents live in, when they share one.
fn district_of(st: &State, stops: &[String]) -> Option<String> {
    let ds: BTreeSet<&str> = stops.iter().filter_map(|s| st.residents.get(s)).map(|v| v.district.as_str()).collect();
    match ds.len() {
        1 => ds.into_iter().next().map(str::to_string),
        _ => None,
    }
}

/// Roots, blast radii, and the root's clear first on every block in its chain.
fn chain(out: &mut BTreeMap<String, BlockView>, _st: &State) {
    let ids: Vec<String> = out.keys().cloned().collect();
    let parent: BTreeMap<String, Option<String>> =
        out.iter().map(|(k, b)| (k.clone(), b.caused_by.clone().filter(|c| out.contains_key(c)))).collect();
    let root_of = |id: &str| {
        let mut at = id.to_string();
        let mut seen = BTreeSet::new();
        while let Some(Some(p)) = parent.get(&at) {
            if !seen.insert(at.clone()) {
                break;
            }
            at = p.clone();
        }
        at
    };
    // Each block's own loss as who it stops, how many stops, and the stops' summed start (epoch seconds), then
    // summed up its chain: the loss at any moment is stops × now − starts, so the page counts the minutes.
    let own: BTreeMap<String, (BTreeSet<String>, i64, i64)> = out
        .iter()
        .map(|(k, b)| {
            let n = b.stops.len() as i64;
            (k.clone(), (b.stops.iter().cloned().collect(), n, n * b.since.unix_ms().div_euclid(1000)))
        })
        .collect();
    let mut blast = own.clone();
    for id in &ids {
        let mut at = parent.get(id).cloned().flatten();
        let mut seen = BTreeSet::new();
        while let Some(p) = at {
            if !seen.insert(p.clone()) {
                break;
            }
            let (who, n, starts) = own[id].clone();
            let e = blast.entry(p.clone()).or_default();
            e.0.extend(who);
            e.1 += n;
            e.2 += starts;
            at = parent.get(&p).cloned().flatten();
        }
    }
    let roots: BTreeMap<String, String> = ids.iter().map(|id| (id.clone(), root_of(id))).collect();
    let root_clears: BTreeMap<String, Vec<Clear>> = out.iter().map(|(k, b)| (k.clone(), b.clears.clone())).collect();
    for (id, b) in out.iter_mut() {
        let (who, n, starts) = &blast[id];
        let since = if *n > 0 { starts.div_euclid(*n) } else { b.since.unix_ms().div_euclid(1000) };
        b.blast = Blast { residents: who.len() as u32, stopped: *n as u32, since };
        b.root = roots[id].clone();
        if b.root != *id {
            let mut clears = root_clears[&b.root].clone();
            clears.append(&mut b.clears);
            b.clears = clears;
        }
    }
}

/// A repo whose CI GitHub refuses to start: the open PRs it refused, their items, and since when.
#[derive(Debug, PartialEq)]
struct CiStopped {
    prs: Vec<i64>,
    work: BTreeSet<String>,
    since: Ts,
}

/// Per repo, the open PRs GitHub refused to start CI on after the newest job that really ran in that repo, on any of
/// `prs` (open, merged or closed). A refusal loom has no time for can't be placed against the jobs, so it counts for
/// nothing: no rain when loom can't tell.
fn ci_stopped(prs: &[Pr]) -> BTreeMap<String, CiStopped> {
    let at = |c: &Value, key: &str| c.get(key).and_then(Value::as_str).and_then(|t| t.parse::<Ts>().ok());
    // the newest job that really ran, per repo
    let mut ran: BTreeMap<String, Ts> = BTreeMap::new();
    for pr in prs {
        let repo = crate::gh::GhConfig::repo_name(&pr.repo).to_string();
        let newest = pr
            .checks
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| ran_steps(c))
            .filter_map(|c| at(c, "started_at"))
            .max();
        if let Some(t) = newest {
            let e = ran.entry(repo).or_insert(t);
            *e = (*e).max(t);
        }
    }
    let mut out: BTreeMap<String, CiStopped> = BTreeMap::new();
    for pr in prs
        .iter()
        .filter(|p| matches!(p.state, PrState::Open | PrState::Draft) && matches!(ci_start(p), CiStart::Refused(_)))
    {
        let repo = crate::gh::GhConfig::repo_name(&pr.repo).to_string();
        let checks = pr.checks.as_array().into_iter().flatten();
        let Some(when) = checks
            .filter(|c| refused_to_start(c))
            .filter_map(|c| at(c, "completed_at").or_else(|| at(c, "started_at")))
            .max()
        else {
            continue;
        };
        if ran.get(&repo).is_some_and(|t| *t >= when) {
            continue;
        }
        let s = out.entry(repo).or_insert_with(|| CiStopped { prs: Vec::new(), work: BTreeSet::new(), since: when });
        s.prs.push(pr.number);
        s.work.extend(pr.work_id.clone());
        s.since = s.since.min(when);
    }
    for s in out.values_mut() {
        s.prs.sort();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(id: &str, caused_by: Option<&str>, stops: &[&str], since_min: i64) -> BlockView {
        let mut b = draft(id, BlockKind::Lock, id.into(), Ts::from_unix_ms(1_800_000_000_000 - since_min * 60_000)).b;
        b.caused_by = caused_by.map(str::to_string);
        b.stops = stops.iter().map(|s| s.to_string()).collect();
        b.clears = vec![clear(id, "coord.get", json!({}), Act::Ordinary, Clearer::Owner, None)];
        b
    }

    fn pr(repo: &str, number: i64, checks: Value) -> Pr {
        let mut p: Pr = serde_json::from_value(json!({
            "url": format!("https://github.com/{repo}/pull/{number}"), "repo": repo, "number": number,
            "author_id": null, "branch": null, "base": null, "work_id": null, "title": null, "state": "open",
            "review": "none", "awaiting": "none", "review_rounds": 0, "ci": "failure", "checks": checks,
            "head_sha": "1234567abcd", "merge_sha": null, "opened_at": null, "merged_at": null,
            "synced_at": "2026-12-25T09:00:00.000Z", "detail": {}
        }))
        .unwrap();
        p.work_id = Some(format!("W-{number}"));
        p
    }

    fn refused(at: &str) -> Value {
        json!({"app": "github-actions", "name": "build", "conclusion": "failure", "state": "failure", "steps": 0,
            "started_at": at, "completed_at": at,
            "not_started": "The job was not started because recent account payments have failed or your spending limit needs to be increased."})
    }

    fn ran(at: &str, conclusion: &str) -> Value {
        json!({"app": "github-actions", "name": "build", "conclusion": conclusion, "state": conclusion, "steps": 9,
            "started_at": at, "completed_at": at, "not_started": null})
    }

    #[test]
    fn ci_rains_only_while_github_still_refuses_and_names_the_prs() {
        let old = [
            pr("o/loom", 9, json!([refused("2026-12-17T03:42:00.000Z")])),
            pr("o/loom", 38, json!([refused("2026-12-23T10:59:00.000Z")])),
        ];
        let stopped = ci_stopped(&old);
        assert_eq!(stopped["loom"].prs, vec![9, 38]);
        assert_eq!(stopped["loom"].since, "2026-12-17T03:42:00.000Z".parse::<Ts>().unwrap());
        assert!(stopped["loom"].work.contains("W-38"));
        // a later PR whose jobs ran, green or red: GitHub starts jobs again, the old PRs only need a re-run
        for conclusion in ["success", "failure"] {
            let mut now = old.to_vec();
            let mut p = pr("o/loom", 67, json!([ran("2026-12-25T09:05:00.000Z", conclusion)]));
            p.ci = if conclusion == "success" { crate::domain::model::CiState::Success } else { p.ci };
            now.push(p);
            assert!(ci_stopped(&now).is_empty(), "{conclusion}");
        }
        // a job that ran between two refusals: only the PR refused after it is still stopped, from its refusal
        let mut later = old.to_vec();
        later.push(pr("o/loom", 30, json!([ran("2026-12-20T00:00:00.000Z", "success")])));
        let stopped = ci_stopped(&later);
        assert_eq!(stopped["loom"].prs, vec![38]);
        assert_eq!(stopped["loom"].since, "2026-12-23T10:59:00.000Z".parse::<Ts>().unwrap());
        // the newer PRs merged: their jobs still say GitHub starts jobs again
        let mut merged = pr("o/loom", 67, json!([ran("2026-12-25T09:05:00.000Z", "success")]));
        merged.state = PrState::Merged;
        let mut now = old.to_vec();
        now.push(merged);
        assert!(ci_stopped(&now).is_empty());
        // a refused job has a start time too: it is no sign that jobs run again
        let mut both = old.to_vec();
        both.push(pr("o/loom", 70, json!([refused("2026-12-25T09:05:00.000Z")])));
        assert_eq!(ci_stopped(&both)["loom"].prs, vec![9, 38, 70]);
        // a refusal with no time can't be placed against the jobs: no rain
        let untimed = json!([{"app": "github-actions", "name": "build", "conclusion": "failure", "state": "failure", "steps": 0,
            "not_started": "The job was not started because recent account payments have failed."}]);
        assert!(ci_stopped(&[pr("o/loom", 71, untimed)]).is_empty());
    }

    #[test]
    fn a_chain_has_one_root_and_the_root_carries_the_whole_loss() {
        let now = Ts::from_unix_ms(1_800_000_000_000);
        let mut out: BTreeMap<String, BlockView> = [
            block("disk", None, &[], 0),
            block("lock:heavy", Some("disk"), &["a_1", "a_2"], 10),
            block("slot:builders", Some("lock:heavy"), &["s_kai"], 30),
        ]
        .into_iter()
        .map(|b| (b.id.clone(), b))
        .collect();
        chain(&mut out, &State::default());
        assert!(out.values().all(|b| b.root == "disk"), "disk → heavy lock → builder slots");
        assert_eq!(out["disk"].blast.residents, 3);
        assert_eq!(out["disk"].blast.resident_minutes(now), 2 * 10 + 30, "{:?}", out["disk"].blast);
        let later = Ts::from_unix_ms(1_800_000_000_000 + 5 * 60_000);
        assert_eq!(out["disk"].blast.resident_minutes(later), 2 * 15 + 35, "the page's count goes on without the core");
        assert_eq!(out["lock:heavy"].blast.residents, 3, "the lock's loss includes the slots it holds");
        assert_eq!(out["slot:builders"].clears[0].label, "disk", "the root's clear comes first");
    }

    #[test]
    fn a_cycle_of_causes_cannot_loop() {
        let mut out: BTreeMap<String, BlockView> = [block("a", Some("b"), &["x"], 1), block("b", Some("a"), &["y"], 1)]
            .into_iter()
            .map(|b| (b.id.clone(), b))
            .collect();
        chain(&mut out, &State::default());
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn with_no_builder_ceiling_the_slot_clear_opens_the_queue() {
        let none = Builders { live: 4, limit: 0, queued: 2, ceiling: None };
        let c = slot_clear(&none);
        assert_eq!((c.op.as_str(), c.args.clone()), ("coord.get", json!({})), "never a ceiling of 1");
        assert_eq!(slot_title(&none, 2), "2 builders wait for room on this machine · 4 running");
        let measured = Builders { live: 5, limit: 5, queued: 1, ceiling: None };
        assert_eq!(slot_clear(&measured).op, "coord.get", "the machine is full: a ceiling would not start one");
        let roomy = Builders { live: 3, limit: 3, queued: 1, ceiling: Some(8) };
        assert_eq!(slot_clear(&roomy).op, "coord.get", "under its ceiling the machine is what is full");
        let six = Builders { live: 6, limit: 6, queued: 1, ceiling: Some(6) };
        assert_eq!(slot_clear(&six).args["builders"], 7);
        assert_eq!(slot_title(&six, 1), "1 builder waits for a free slot · 6 of 6 in use");
    }

    #[test]
    fn a_critical_clear_says_it_asks_for_proof() {
        let c = clear("x", "decision.card", json!({}), Act::Prod, Clearer::Owner, None);
        assert!(c.proof);
        assert_eq!(c.act, "prod");
        assert!(!clear("x", "capacity.set", json!({}), Act::Ordinary, Clearer::Owner, None).proof);
    }
}
