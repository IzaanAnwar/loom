//! The mistake history: what went wrong, kept so repos, instructions, skills and tooling can be fixed. A
//! record holds what a hook or the harness transcript saw (`observed`), or what a person (`human`) or an agent
//! (`agent_claim`) wrote, and points into the local transcript instead of copying it. Never model text or prompts,
//! never a transcript copy, and nothing leaves the machine.
//!
//! Each record's outcome comes from its facts (`Outcome::derive`), and records that are the same failure
//! form a class (`MC-n`) with its enforcement. Two weak-enforced mistakes in a class open an item to make it
//! impossible; a mistake joining an enforced class is a leak and raises the level the next enforcement needs.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Ctx, emit};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::input::WorkCreate;
use crate::domain::mask::{credential_in, mask_command};
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{MistakeQuery, Reader, Tx};

/// The cap on a stored tool input or error text.
pub const TEXT_CAP: usize = 4096;
pub const NOTE_CAP: usize = 2000;
const CONTEXT_BUCKETS: [(&str, i64); 3] = [("under 50k", 50_000), ("50k-150k", 150_000), ("over 150k", i64::MAX)];
const UNKNOWN: &str = "unknown";

/// A record with only its kind, provenance and time; the caller fills in what it saw.
pub fn draft(kind: MistakeKind, provenance: Provenance, at: Ts) -> Mistake {
    Mistake {
        id: String::new(),
        kind,
        provenance,
        signal: None,
        at,
        recorded_at: at,
        recorded_by: String::new(),
        session_id: None,
        run_id: None,
        agent_id: None,
        work_id: None,
        repo: None,
        cwd: None,
        git_head: None,
        git_branch: None,
        tool: None,
        tool_input: None,
        exit_code: None,
        is_error: None,
        error_text: None,
        loaded: Vec::new(),
        context_tokens: None,
        transcript_path: None,
        transcript_ref: None,
        detected_by: None,
        fix_ref: None,
        impact_ref: None,
        outcome: Outcome::CaughtBeforeMerge,
        class_id: None,
        caused_by: None,
        files: Vec::new(),
        leak: false,
        caught_at: None,
        should_catch_at: None,
        source: None,
        notes: Vec::new(),
    }
}

fn clip(s: &str, cap: usize) -> String {
    if s.len() <= cap {
        return s.to_string();
    }
    let mut end = cap;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

/// Each line that looks like it carries a credential is withheld, then the text is cut to `cap` bytes.
pub fn scrub(text: &str, cap: usize) -> String {
    clip(&crate::domain::mask::withhold_lines(text), cap)
}

/// A tool call's input as stored: a Bash command masked as loom masks every command, every string scrubbed, the JSON
/// cut to `TEXT_CAP`.
pub fn scrub_input(input: &Value) -> String {
    fn walk(v: &mut Value, key: Option<&str>) {
        match v {
            Value::String(s) => {
                let masked = if key == Some("command") { mask_command(s) } else { s.clone() };
                *s = scrub(&masked, usize::MAX);
            }
            Value::Array(items) => items.iter_mut().for_each(|i| walk(i, key)),
            Value::Object(map) => map.iter_mut().for_each(|(k, i)| walk(i, Some(k.as_str()))),
            _ => {}
        }
    }
    let mut v = input.clone();
    walk(&mut v, None);
    clip(&v.to_string(), TEXT_CAP)
}

#[derive(Clone, Copy, PartialEq)]
enum RefKind {
    Url,
    Pr,
    Commit,
    File,
    LoomId,
    Ulid,
}

fn ref_kind(v: &str) -> Option<RefKind> {
    let hex = |s: &str| (7..=40).contains(&s.len()) && s.chars().all(|c| c.is_ascii_hexdigit());
    if v.starts_with("https://") || v.starts_with("http://") {
        return Some(RefKind::Url);
    }
    if let Some((repo, n)) = v.rsplit_once('#')
        && !repo.is_empty()
        && !n.is_empty()
        && n.chars().all(|c| c.is_ascii_digit())
    {
        return Some(RefKind::Pr);
    }
    if hex(v) {
        return Some(RefKind::Commit);
    }
    if let Some((prefix, n)) = v.split_once('-')
        && crate::domain::item_key::key_shaped(prefix)
        && !prefix.bytes().any(|b| b.is_ascii_lowercase())
        && !n.is_empty()
        && n.chars().all(|c| c.is_ascii_digit())
    {
        return Some(RefKind::LoomId);
    }
    if v.len() == 26 && v.chars().all(|c| c.is_ascii_digit() || c.is_ascii_uppercase()) {
        return Some(RefKind::Ulid);
    }
    let path = v.split_once(':').map_or(v, |(p, _)| p);
    if path.contains('/') || path.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && !ext.is_empty()) {
        return Some(RefKind::File);
    }
    None
}

/// `--fix` names what changed so it can't happen again: a commit, a PR or a file.
pub fn fix_ref(v: &str) -> Result<String> {
    checked(
        "--fix",
        v,
        &[RefKind::Url, RefKind::Pr, RefKind::Commit, RefKind::File],
        "a commit SHA, a PR (repo#N or its URL) or a file path",
    )
}

/// `--caused-by` names the merged PR that brought it in.
pub fn caused_by_ref(v: &str) -> Result<String> {
    let v = checked("--caused-by", v, &[RefKind::Url, RefKind::Pr], "a PR (repo#N or its URL)")?;
    if v.starts_with("http") && !v.contains("/pull/") {
        return Err(Error::usage(format!("--caused-by must be a PR (repo#N or its URL): {v:?}")));
    }
    Ok(v)
}

/// `--file` is a path in the repo.
pub fn file_ref(v: &str) -> Result<String> {
    checked("--file", v, &[RefKind::File], "a file path")
}

/// `--impact` points at what shows the cost: a run, a PR, a release, evidence, a work item, a decision or a URL.
pub fn impact_ref(v: &str) -> Result<String> {
    checked(
        "--impact",
        v,
        &[RefKind::Url, RefKind::Pr, RefKind::Commit, RefKind::LoomId, RefKind::Ulid],
        "a run or evidence id, a PR (repo#N or its URL), REL-n, ITEM-n, D-n, M-n, a commit or a URL",
    )
}

fn checked(flag: &str, v: &str, allowed: &[RefKind], what: &str) -> Result<String> {
    let v = v.trim();
    if v.is_empty() || v.chars().any(char::is_whitespace) || !ref_kind(v).is_some_and(|k| allowed.contains(&k)) {
        return Err(Error::usage(format!("{flag} must be a link someone can check, {what}: {v:?}")));
    }
    if credential_in(v).is_some() {
        return Err(Error::refused(format!("{flag} looks like it carries a credential; not stored")));
    }
    Ok(v.to_string())
}

fn note_text(text: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(Error::usage("the note is empty"));
    }
    if text.chars().count() > NOTE_CAP {
        return Err(Error::usage(format!(
            "a note is at most {NOTE_CAP} characters: point at the transcript or a file instead of pasting it"
        )));
    }
    if let Some(what) = credential_in(text) {
        return Err(Error::refused(format!("the note looks like it carries {what}; not stored")));
    }
    Ok(text.to_string())
}

/// Who wrote a note: the owner or a reviewer at a terminal or on the board (`human`), else an agent (`agent_claim`).
pub(crate) fn writer(ctx: &Ctx) -> Provenance {
    if ctx.is_human() { Provenance::Human } else { Provenance::AgentClaim }
}

/// Stores `m` as `MK-n` with its outcome from its facts; a hook-observed record joins the class its exact rule
/// names. `None` when `dedupe` was recorded already (a hook seeing the same tool call twice).
pub fn record(tx: &mut dyn Tx, ctx: &Ctx, mut m: Mistake, dedupe: Option<&str>) -> Result<Option<Mistake>> {
    if let Some(key) = dedupe
        && tx.has_mistake_dedupe(key)?
    {
        return Ok(None);
    }
    let num = tx.max_mistake_num()? + 1;
    m.id = format!("MK-{num}");
    m.recorded_at = ctx.now;
    m.recorded_by = ctx.actor.id.clone();
    m.tool_input = m.tool_input.map(|s| clip(&s, TEXT_CAP));
    m.error_text = m.error_text.map(|s| scrub(&s, TEXT_CAP));
    m.outcome = Outcome::derive(&m, &facts(&*tx, ctx.cfg, &m)?);
    let class = match m.class_id.take() {
        Some(c) => Some(c),
        None => match exact_rule(&m) {
            Some(rule) if is_hook_observed(&m) && m.by_loom() => tx.mistake_class_by_rule(&rule)?.map(|c| c.id),
            _ => None,
        },
    };
    let notes = std::mem::take(&mut m.notes);
    tx.insert_mistake(&m, num, dedupe)?;
    for note in &notes {
        tx.add_mistake_note(&m.id, note)?;
    }
    let ev = ctx.event(ty::MISTAKE_RECORDED).work(m.work_id.as_deref()).subject(m.id.clone()).data(json!({
        "kind": m.kind,
        "provenance": m.provenance,
        "signal": m.signal,
        "tool": m.tool,
        "repo": m.repo,
        "outcome": m.outcome,
    }));
    emit(tx, ctx, ev)?;
    if let Some(c) = class {
        join(tx, ctx, &mut m, &c)?;
    }
    m.notes = tx.mistake_notes(&m.id)?;
    Ok(Some(m))
}

/// The facts `Outcome::derive` reads: whether the linked PR (`caused_by`, else a PR `impact_ref`) had merged when
/// it happened, and whether `impact_ref` is a run on a merged commit or tag.
pub fn facts(r: &dyn Reader, cfg: &Config, m: &Mistake) -> Result<OutcomeFacts> {
    let linked = m.caused_by.as_deref().or(m.impact_ref.as_deref()).and_then(|x| super::proof::pr_url(cfg, x));
    let merged_before = match linked {
        Some(url) => r.pr(&url)?.and_then(|p| p.merged_at).is_some_and(|at| at <= m.at),
        None => false,
    };
    let run = match m.impact_ref.as_deref().filter(|x| x.starts_with("https://")) {
        Some(url) => r.deploy_by_url(url)?,
        None => None,
    };
    Ok(OutcomeFacts { merged_before, ran_after_merge: run.is_some(), ran_on: run.and_then(|d| d.branch) })
}

/// The layer that caught `m`: the first `[[layer]]` whose selectors all match its facts. Guard hits and records no
/// layer describes (the owner noticing, say) are at none.
pub fn caught_at(layers: &[crate::config::Layer], m: &Mistake, f: &OutcomeFacts) -> Option<String> {
    if m.outcome == Outcome::Prevented {
        return None;
    }
    let merged = f.merged_before || f.ran_after_merge || m.signal.as_deref() == Some(CI_FAILED);
    let fits = |l: &crate::config::Layer| {
        let given = !l.detected_by.is_empty() || !l.signals.is_empty() || l.merged.is_some() || !l.refs.is_empty();
        given
            && (l.detected_by.is_empty() || m.detected_by.is_some_and(|d| l.detected_by.contains(&d)))
            && (l.signals.is_empty() || m.signal.as_ref().is_some_and(|s| l.signals.contains(s)))
            && l.merged.is_none_or(|want| want == merged)
            && (l.refs.is_empty()
                || f.ran_on
                    .as_deref()
                    .or(m.git_branch.as_deref())
                    .is_some_and(|b| l.refs.iter().any(|g| crate::gh::glob::glob_match(g, b))))
    };
    layers.iter().find(|l| fits(l)).map(|l| l.id.clone())
}

/// `m` with what is worked out when read: the layer that caught it.
fn placed(r: &dyn Reader, cfg: &Config, layers: &[crate::config::Layer], mut m: Mistake) -> Result<Mistake> {
    m.caught_at = caught_at(layers, &m, &facts(r, cfg, &m)?);
    Ok(m)
}

/// `--should-catch-at` names a configured layer.
pub fn layer_ref(cfg: &Config, v: &str) -> Result<String> {
    let layers = cfg.layers();
    if layers.iter().any(|l| l.id == v) {
        return Ok(v.to_string());
    }
    let ids: Vec<String> = layers.into_iter().map(|l| l.id).collect();
    Err(Error::usage(format!("--should-catch-at is one of the layers {}: {v:?}", ids.join(", "))))
}

/// Recorded by a hook or by sync on its own, not flagged by someone from a transcript.
fn is_hook_observed(m: &Mistake) -> bool {
    let auto = |s: &str| GUARD_SIGNALS.contains(&s) || s == "repeated_failure" || s == CI_FAILED;
    m.provenance == Provenance::Observed && m.signal.as_deref().is_some_and(auto)
}

/// A permission check that failed because the classifier couldn't be reached: nothing the agent did, so not
/// a mistake (30 of the first 49 permission records were this).
pub fn is_outage(reason: &str) -> bool {
    reason.trim().eq_ignore_ascii_case("classifier unavailable")
}

/// The same guard across calls: the signal and its message with what varies per call taken out (backticked commands,
/// URLs, ids, numbers and parenthesised detail), up to its first clause.
pub fn guard_key(signal: &str, error: &str) -> String {
    let exit_line =
        |l: &str| l.strip_prefix("Exit code ").is_some_and(|n| n.trim().chars().all(|c| c.is_ascii_digit()));
    let text = error.lines().map(str::trim).find(|l| !l.is_empty() && !exit_line(l)).unwrap_or("");
    // Loom's own refusals start "loom: "; that word named 179 different stops as one guard.
    let text = text.strip_prefix("loom:").map(str::trim_start).unwrap_or(text);
    let mut out = String::new();
    let mut depth = 0usize;
    let mut tick = false;
    for word in text.split_whitespace() {
        let mut w = String::new();
        for c in word.chars() {
            match c {
                '`' => {
                    if !tick && depth == 0 {
                        w.push('…');
                    }
                    tick = !tick;
                }
                '(' if !tick => depth += 1,
                ')' if !tick => depth = depth.saturating_sub(1),
                _ if tick || depth > 0 => {}
                _ => w.push(c),
            }
        }
        if w.starts_with("http") || w.chars().any(|c| c.is_ascii_digit()) {
            w = "…".into();
        }
        let stop = w.ends_with([':', '.', ';']) && !tick && depth == 0;
        let w = w.trim_end_matches([':', '.', ';', ',']);
        if !w.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(w);
        }
        if stop || out.len() > 90 {
            break;
        }
    }
    format!("{signal}: {}", clip(&out, 100))
}

/// The key a hook-observed record joins a class by: its guard, or the CI workflow that failed.
pub fn exact_rule(m: &Mistake) -> Option<String> {
    let signal = m.signal.as_deref()?;
    if signal == CI_FAILED {
        return Some(format!("ci:{}:{}", m.repo.as_deref()?, m.tool.as_deref()?));
    }
    if m.outcome == Outcome::Prevented && signal != "flagged" {
        return Some(format!("guard:{}", guard_key(signal, m.error_text.as_deref().unwrap_or(""))));
    }
    None
}

/// The signal of a red run on a merged commit or a tag, recorded by sync.
pub const CI_FAILED: &str = "ci_failed";

/// The dedupe key of the code defect a red run (its URL, else its id) recorded.
pub fn ci_dedupe(run: &str) -> String {
    format!("ci:{run}")
}

/// A `deploy.finished` that failed (not cancelled) on a merged commit or a tag: an observed, escaped `code_defect`
/// in the repo, caused by the PR merged at that commit, once per run.
pub fn from_deploy(tx: &mut dyn Tx, ctx: &Ctx, ev: &Event) -> Result<Option<Mistake>> {
    let s = |k: &str| ev.data.get(k).and_then(Value::as_str).map(str::to_string);
    if s("conclusion").as_deref() != Some("failure") {
        return Ok(None);
    }
    let (Some(run), Some(repo), Some(workflow)) = (ev.subject.clone(), s("repo"), s("workflow")) else {
        return Ok(None);
    };
    let name = repo.rsplit('/').next().unwrap_or(&repo).to_string();
    let on = s("branch").unwrap_or_else(|| "a tag".into());
    let sha = s("sha");
    let mut m = draft(MistakeKind::CodeDefect, Provenance::Observed, ev.ts);
    m.signal = Some(CI_FAILED.into());
    m.detected_by = Some(DetectedBy::Ci);
    m.work_id = ev.work_id.clone();
    m.repo = Some(name);
    m.tool = Some(workflow.clone());
    m.git_branch = s("branch");
    m.git_head = sha.clone();
    m.error_text = Some(format!(
        "{workflow} failed on {on} at {}",
        sha.as_deref().map_or("its commit", |x| &x[..x.len().min(10)])
    ));
    m.impact_ref = run.starts_with("https://").then(|| run.clone());
    m.caused_by = s("pr");
    record(tx, ctx, m, Some(&ci_dedupe(&run)))
}

/// Two mistakes in a class enforced at most by words open one item to make it impossible.
pub const REPEATS: usize = 2;

/// What joining a class did.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Joined {
    pub class_id: String,
    pub leak: bool,
    /// The item the repeat rule opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened: Option<String>,
}

/// Puts `m` in class `class_id`, then the class rules: a leak when the class is enforced, the repeat rule when the
/// class has `REPEATS` mistakes and its enforcement is weak. Guard hits join without either.
pub fn join(tx: &mut dyn Tx, ctx: &Ctx, m: &mut Mistake, class_id: &str) -> Result<Joined> {
    let mut c = tx.mistake_class(class_id)?.ok_or_else(|| Error::not_found("mistake class", class_id))?;
    if c.kind != m.kind {
        return Err(Error::usage(format!(
            "{} is a class of {} mistakes; {} is {} (change it with --set-kind)",
            c.id, c.kind, m.id, m.kind
        )));
    }
    if c.status == ClassStatus::Retired {
        return Err(Error::usage(format!("{} is retired: start a new class with --new-class", c.id)));
    }
    let counts = m.outcome != Outcome::Prevented;
    m.class_id = Some(c.id.clone());
    m.leak = counts && c.status == ClassStatus::Enforced && c.enforced_at.is_none_or(|t| m.at >= t);
    tx.update_mistake(m)?;
    let mut out = Joined { class_id: c.id.clone(), leak: m.leak, opened: None };
    if m.leak {
        c.status = ClassStatus::Open;
        c.min_level = c.level.up();
        c.updated_at = ctx.now;
        tx.put_mistake_class(&c)?;
        class_event(tx, ctx, &c, "leaked", json!({"mistake": m.id, "needs": c.min_level}))?;
    } else if counts && c.level.is_weak() && c.work_id.is_none() && c.status == ClassStatus::Open {
        let members = tx.class_members(&c.id)?;
        let counted: Vec<&Mistake> = members.iter().filter(|x| x.outcome != Outcome::Prevented).collect();
        if counted.len() >= REPEATS {
            let opened = open_item(tx, ctx, &c, &counted)?;
            c.work_id = Some(opened.clone());
            c.updated_at = ctx.now;
            tx.put_mistake_class(&c)?;
            class_event(tx, ctx, &c, "item_opened", json!({"work": opened}))?;
            out.opened = Some(opened);
        }
    }
    let ev = ctx.event(ty::MISTAKE_NOTED).work(m.work_id.as_deref()).subject(m.id.clone()).data(json!({
        "class": c.id, "leak": m.leak, "outcome": m.outcome, "provenance": writer(ctx),
    }));
    emit(tx, ctx, ev)?;
    Ok(out)
}

fn class_event(tx: &mut dyn Tx, ctx: &Ctx, c: &MistakeClass, what: &str, data: Value) -> Result<()> {
    let mut d = json!({"what": what, "level": c.level, "status": c.status, "ref": c.enforcement_ref});
    if let (Some(o), Some(extra)) = (d.as_object_mut(), data.as_object()) {
        o.extend(extra.clone());
    }
    emit(tx, ctx, ctx.event(ty::CLASS_CHANGED).work(c.work_id.as_deref()).subject(c.id.clone()).data(d)).map(|_| ())
}

/// The repeat rule's item: "Make <class> impossible in <repo>", with the evidence.
fn open_item(tx: &mut dyn Tx, ctx: &Ctx, c: &MistakeClass, members: &[&Mistake]) -> Result<String> {
    let place = c.repo.as_deref().map(|r| format!(" in {r}")).unwrap_or_default();
    let mut body = vec![
        format!(
            "{} ({}) happened {} times and is enforced at most by words ({}).",
            c.id,
            c.title,
            members.len(),
            c.level
        ),
        String::new(),
        "Evidence:".into(),
    ];
    for m in members {
        let link = m.impact_ref.as_deref().or(m.caused_by.as_deref()).map(|l| format!(" · {l}")).unwrap_or_default();
        body.push(format!("- {} {} {}{link}", m.id, m.at, m.outcome));
    }
    body.push(String::new());
    body.push(format!(
        "Fix it at the highest level that works (the `correct` skill), prove the check fails on {}, then \
         `loom mistake class {} --enforced <level> --ref <commit> --proven-by MK-n`.",
        members.last().map_or("a past mistake", |m| m.id.as_str()),
        c.id
    ));
    let input = WorkCreate {
        title: format!("Make {}{place} impossible", c.title),
        body_md: body.join("\n"),
        kind: Some(WorkType::Chore),
        repo: c.repo.clone(),
        areas: c.scope.iter().filter(|s| !s.contains(['/', '*'])).cloned().collect(),
        ..Default::default()
    };
    Ok(super::work::create(tx, ctx, &input)?.work.id)
}

/// `--new-class`: a class started from `m`, with its kind and repo, and its exact rule when a hook or sync saw it.
pub fn new_class(tx: &mut dyn Tx, ctx: &Ctx, title: &str, m: &Mistake, scope: Option<String>) -> Result<MistakeClass> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 120 {
        return Err(Error::usage("a class title is 1 to 120 characters: name the failure, not the fix"));
    }
    let rule = if is_hook_observed(m) { exact_rule(m) } else { None };
    if let Some(r) = &rule
        && let Some(c) = tx.mistake_class_by_rule(r)?
    {
        return Err(Error::usage(format!("{} already holds this record's rule: join it with --class {}", c.id, c.id)));
    }
    let num = tx.max_class_num()? + 1;
    let c = MistakeClass {
        id: format!("MC-{num}"),
        title: title.to_string(),
        kind: m.kind,
        repo: m.repo.clone(),
        scope,
        rule,
        level: EnforceLevel::None,
        min_level: EnforceLevel::None,
        enforcement_ref: None,
        proven_by: None,
        enforced_at: None,
        status: ClassStatus::Open,
        work_id: None,
        created_by: ctx.actor.id.clone(),
        created_at: ctx.now,
        updated_at: ctx.now,
    };
    tx.put_mistake_class(&c)?;
    let ev = ctx.event(ty::CLASS_CREATED).subject(c.id.clone()).data(json!({
        "title": c.title, "kind": c.kind, "repo": c.repo, "rule": c.rule, "from": m.id,
    }));
    emit(tx, ctx, ev)?;
    Ok(c)
}

/// The class whose exact rule is `rule`, started with `title` when there is none yet.
pub fn class_for_rule(tx: &mut dyn Tx, ctx: &Ctx, rule: &str, title: &str, m: &Mistake) -> Result<String> {
    if let Some(c) = tx.mistake_class_by_rule(rule)? {
        return Ok(c.id);
    }
    let num = tx.max_class_num()? + 1;
    let c = MistakeClass {
        id: format!("MC-{num}"),
        title: title.to_string(),
        kind: m.kind,
        repo: m.repo.clone(),
        scope: None,
        rule: Some(rule.to_string()),
        level: EnforceLevel::None,
        min_level: EnforceLevel::None,
        enforcement_ref: None,
        proven_by: None,
        enforced_at: None,
        status: ClassStatus::Open,
        work_id: None,
        created_by: ctx.actor.id.clone(),
        created_at: ctx.now,
        updated_at: ctx.now,
    };
    tx.put_mistake_class(&c)?;
    let ev = ctx.event(ty::CLASS_CREATED).subject(c.id.clone()).data(json!({
        "title": c.title, "kind": c.kind, "repo": c.repo, "rule": c.rule, "from": m.id,
    }));
    emit(tx, ctx, ev)?;
    Ok(c.id)
}

/// Which class a record goes in: an existing one, or a new one with this title.
#[derive(Clone, Debug, Default)]
pub struct ClassChoice {
    pub class: Option<String>,
    pub new_class: Option<String>,
    pub scope: Option<String>,
}

/// Joins `m` to the class chosen, if any.
pub fn choose(tx: &mut dyn Tx, ctx: &Ctx, m: &mut Mistake, choice: &ClassChoice) -> Result<Option<Joined>> {
    let id = match (&choice.class, &choice.new_class) {
        (Some(_), Some(_)) => return Err(Error::usage("pass --class or --new-class, not both")),
        (Some(c), None) => c.clone(),
        (None, Some(title)) => new_class(tx, ctx, title, m, choice.scope.clone())?.id,
        (None, None) => return Ok(None),
    };
    if m.class_id.as_deref() == Some(id.as_str()) {
        return Ok(None);
    }
    join(tx, ctx, m, &id).map(Some)
}

/// `loom mistake class MC-n --enforced <level> --ref <x>`: how the class is made impossible now.
#[derive(Clone, Debug, Default)]
pub struct Enforcement {
    pub level: Option<EnforceLevel>,
    pub reference: Option<String>,
    pub proven_by: Option<String>,
    pub retire: bool,
    pub title: Option<String>,
    pub scope: Option<String>,
}

pub fn set_class(tx: &mut dyn Tx, ctx: &Ctx, id: &str, e: &Enforcement) -> Result<MistakeClass> {
    let mut c = tx.mistake_class(id)?.ok_or_else(|| Error::not_found("mistake class", id))?;
    if e.level.is_none() && !e.retire && e.title.is_none() && e.scope.is_none() && e.proven_by.is_none() {
        return Err(Error::usage(
            "nothing to set: pass --enforced with --ref, --proven-by, --retire, --title or --scope",
        ));
    }
    let mut what = "edited";
    if let Some(level) = e.level {
        if level != EnforceLevel::None && e.reference.is_none() {
            return Err(Error::usage("--enforced needs --ref: the commit, file or hook rule that enforces it"));
        }
        if !level.at_least(c.min_level) {
            return Err(Error::refused(format!(
                "{} leaked through its enforcement: the next one must be {} or stronger",
                c.id, c.min_level
            )));
        }
        c.level = level;
        c.enforcement_ref = e.reference.as_deref().map(fix_ref).transpose()?;
        c.status = if level == EnforceLevel::None { ClassStatus::Open } else { ClassStatus::Enforced };
        c.enforced_at = (level != EnforceLevel::None).then_some(ctx.now);
        what = "enforced";
    }
    if let Some(p) = &e.proven_by {
        let m = tx.mistake(p)?.ok_or_else(|| Error::not_found("mistake", p))?;
        if m.class_id.as_deref() != Some(c.id.as_str()) {
            return Err(Error::usage(format!("{} is not in {}: --proven-by names one of its mistakes", m.id, c.id)));
        }
        c.proven_by = Some(m.id);
    }
    if let Some(t) = &e.title {
        c.title = t.trim().to_string();
    }
    if let Some(s) = &e.scope {
        c.scope = Some(s.trim().to_string()).filter(|s| !s.is_empty());
    }
    if e.retire {
        c.status = ClassStatus::Retired;
        what = "retired";
    }
    c.updated_at = ctx.now;
    tx.put_mistake_class(&c)?;
    class_event(tx, ctx, &c, what, json!({"proven_by": c.proven_by}))?;
    Ok(c)
}

/// One class with what its mistakes add up to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClassRow {
    #[serde(flatten)]
    pub class: MistakeClass,
    /// Its mistakes that aren't guard hits.
    pub count: usize,
    pub escaped: usize,
    pub caught: usize,
    /// Guard hits it stopped.
    pub prevented: usize,
    pub leaks: Vec<String>,
    pub last_seen: Option<Ts>,
}

pub fn class_row(r: &dyn Reader, c: MistakeClass) -> Result<ClassRow> {
    let members = r.class_members(&c.id)?;
    let n = |o: Outcome| members.iter().filter(|m| m.outcome == o).count();
    Ok(ClassRow {
        count: members.len() - n(Outcome::Prevented),
        escaped: n(Outcome::Escaped),
        caught: n(Outcome::CaughtBeforeMerge),
        prevented: n(Outcome::Prevented),
        leaks: members.iter().filter(|m| m.leak).map(|m| m.id.clone()).collect(),
        last_seen: members.first().map(|m| m.at),
        class: c,
    })
}

/// `loom mistake classes`: open classes first, most escapes first; retired ones only with `all`.
pub fn classes(r: &dyn Reader, repo: Option<&str>, all: bool) -> Result<Vec<ClassRow>> {
    let mut out = Vec::new();
    for c in r.mistake_classes()? {
        if repo.is_some_and(|x| c.repo.as_deref() != Some(x)) || (!all && c.status == ClassStatus::Retired) {
            continue;
        }
        out.push(class_row(r, c)?);
    }
    let rank = |s: ClassStatus| match s {
        ClassStatus::Open => 0,
        ClassStatus::Enforced => 1,
        ClassStatus::Retired => 2,
    };
    out.sort_by(|a, b| {
        rank(a.class.status)
            .cmp(&rank(b.class.status))
            .then(b.leaks.len().cmp(&a.leaks.len()))
            .then(b.escaped.cmp(&a.escaped))
            .then(b.count.cmp(&a.count))
            .then(a.class.id.cmp(&b.class.id))
    });
    Ok(out)
}

/// The class `loom mistake add` offers for a record it didn't put in one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Suggestion {
    pub class_id: String,
    pub title: String,
    /// `same rule`, `near MK-n (0.91)` or `shares words`.
    pub why: String,
}

/// Words of 3+ characters, lowercased.
fn words(s: &str) -> BTreeSet<String> {
    s.split(|c: char| !c.is_alphanumeric()).filter(|t| t.len() >= 3).map(str::to_lowercase).collect()
}

fn text_of(m: &Mistake) -> String {
    let mut t = m.error_text.as_deref().map(|e| e.lines().take(3).collect::<Vec<_>>().join(" ")).unwrap_or_default();
    for n in &m.notes {
        t.push(' ');
        t.push_str(&n.text);
    }
    t
}

/// Classes whose words overlap a record's this much (Jaccard) are its suggestion when the vectors can't say.
const SHARES_WORDS_AT: f64 = 0.2;

/// The nearest open or enforced class of the same kind and repo. A hook-observed record only by its exact rule;
/// others by `near` (mistakes near it by meaning, best first, from search's vectors) when given, else by words.
pub fn suggest(r: &dyn Reader, m: &Mistake, near: &[(String, f32)]) -> Result<Option<Suggestion>> {
    if m.class_id.is_some() {
        return Ok(None);
    }
    if is_hook_observed(m) {
        let Some(rule) = exact_rule(m) else { return Ok(None) };
        return Ok(r.mistake_class_by_rule(&rule)?.map(|c| Suggestion {
            class_id: c.id,
            title: c.title,
            why: "same rule".into(),
        }));
    }
    let fits = |c: &MistakeClass| {
        c.kind == m.kind && c.status != ClassStatus::Retired && (c.repo.is_none() || c.repo == m.repo)
    };
    for (id, cos) in near {
        let Some(other) = r.mistake(id)? else { continue };
        if let Some(c) = other.class_id.as_deref().map(|c| r.mistake_class(c)).transpose()?.flatten()
            && fits(&c)
        {
            return Ok(Some(Suggestion { class_id: c.id, title: c.title, why: format!("near {id} ({cos:.2})") }));
        }
    }
    let mine = words(&text_of(m));
    if mine.is_empty() {
        return Ok(None);
    }
    let mut best: Option<(f64, MistakeClass)> = None;
    for c in r.mistake_classes()?.into_iter().filter(fits) {
        let mut theirs = words(&c.title);
        for x in r.class_members(&c.id)?.iter().take(5) {
            let mut x = x.clone();
            x.notes = r.mistake_notes(&x.id)?;
            theirs.extend(words(&text_of(&x)));
        }
        let union = mine.union(&theirs).count();
        let score = if union == 0 { 0.0 } else { mine.intersection(&theirs).count() as f64 / union as f64 };
        if score >= SHARES_WORDS_AT && best.as_ref().is_none_or(|(b, _)| score > *b) {
            best = Some((score, c));
        }
    }
    Ok(best.map(|(_, c)| Suggestion { class_id: c.id, title: c.title, why: "shares words".into() }))
}

/// `mistake add` and `mistake note`: the fields someone can check, and an optional note.
#[derive(Clone, Debug, Default)]
pub struct Annotation {
    pub kind: Option<MistakeKind>,
    pub detected_by: Option<DetectedBy>,
    pub fix: Option<String>,
    pub impact: Option<String>,
    pub note: Option<String>,
    pub caused_by: Option<String>,
    pub files: Vec<String>,
    pub should_catch_at: Option<String>,
    /// When a statement's mistake happened (a record from the transcript has the call's time).
    pub at: Option<Ts>,
    pub class: ClassChoice,
}

/// A record and what joining its class did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recorded {
    #[serde(flatten)]
    pub mistake: Mistake,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joined: Option<Joined>,
    /// The class offered when none was chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested: Option<Suggestion>,
}

/// `mistake add`: `observed` is what a transcript showed of one tool call; without it the record is the caller's
/// statement (the note), `human` from the owner and `agent_claim` from an agent.
pub fn add(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    kind: MistakeKind,
    observed: Option<Mistake>,
    repo: Option<String>,
    work: Option<String>,
    a: &Annotation,
) -> Result<Recorded> {
    let note = a.note.as_deref().map(note_text).transpose()?;
    let mut m = match observed {
        Some(m) => m,
        None => {
            if note.is_none() || (!ctx.is_human() && a.impact.is_none()) {
                return Err(Error::usage(
                    "without --tool-use the record is a note: pass -m \"<what was wrong>\" and --impact <link that shows \
                     it> (the M-n or D-n where it was said, a PR as repo#N, ITEM-n, a commit or a URL), e.g. `loom \
                     mistake add --kind hallucination -m \"reported a deploy that never ran\" --impact M-123 \
                     --detected-by owner`. It is stored as yours (human, or agent_claim from an agent)",
                ));
            }
            let at = a.at.unwrap_or(ctx.now);
            if at > ctx.now {
                return Err(Error::usage("--at is when it happened: not in the future"));
            }
            draft(kind, writer(ctx), at)
        }
    };
    m.kind = kind;
    m.repo = repo.or(m.repo);
    m.work_id = work.or(m.work_id);
    m.detected_by = a.detected_by;
    m.fix_ref = a.fix.as_deref().map(fix_ref).transpose()?;
    m.impact_ref = a.impact.as_deref().map(impact_ref).transpose()?;
    m.caused_by = a.caused_by.as_deref().map(caused_by_ref).transpose()?;
    m.files = a.files.iter().map(|f| file_ref(f)).collect::<Result<_>>()?;
    m.should_catch_at = a.should_catch_at.as_deref().map(|l| layer_ref(ctx.cfg, l)).transpose()?;
    if let Some(text) = note {
        m.notes =
            vec![MistakeNote { n: 1, provenance: writer(ctx), actor_id: ctx.actor.id.clone(), at: ctx.now, text }];
    }
    let mut m = record(tx, ctx, m, None)?.ok_or_else(|| Error::internal("mistake not recorded"))?;
    let joined = choose(tx, ctx, &mut m, &a.class)?;
    Ok(Recorded { mistake: show(&*tx, ctx.cfg, &m.id)?, joined, suggested: None })
}

/// `mistake note MK-n`: sets the checkable fields given and adds the note as the caller's.
pub fn note(tx: &mut dyn Tx, ctx: &Ctx, id: &str, a: &Annotation) -> Result<Recorded> {
    let mut m = tx.mistake(id)?.ok_or_else(|| Error::not_found("mistake", id))?;
    let text = a.note.as_deref().map(note_text).transpose()?;
    let classed = a.class.class.is_some() || a.class.new_class.is_some();
    if a.kind.is_none()
        && a.detected_by.is_none()
        && a.fix.is_none()
        && a.impact.is_none()
        && a.caused_by.is_none()
        && a.files.is_empty()
        && a.should_catch_at.is_none()
        && !classed
        && text.is_none()
    {
        return Err(Error::usage(
            "nothing to note: pass -m, --set-kind, --detected-by, --fix, --impact, --caused-by, --file, \
             --should-catch-at, --class or --new-class",
        ));
    }
    if a.kind.is_some_and(|k| k != m.kind) && m.class_id.is_some() && !classed {
        m.class_id = None;
        m.leak = false;
    }
    m.kind = a.kind.unwrap_or(m.kind);
    m.detected_by = a.detected_by.or(m.detected_by);
    if let Some(f) = &a.fix {
        m.fix_ref = Some(fix_ref(f)?);
    }
    if let Some(i) = &a.impact {
        m.impact_ref = Some(impact_ref(i)?);
    }
    if let Some(c) = &a.caused_by {
        m.caused_by = Some(caused_by_ref(c)?);
    }
    if !a.files.is_empty() {
        m.files = a.files.iter().map(|f| file_ref(f)).collect::<Result<_>>()?;
    }
    if let Some(l) = &a.should_catch_at {
        m.should_catch_at = Some(layer_ref(ctx.cfg, l)?);
    }
    m.outcome = Outcome::derive(&m, &facts(&*tx, ctx.cfg, &m)?);
    tx.update_mistake(&m)?;
    let n = match text {
        Some(text) => {
            let note = MistakeNote { n: 0, provenance: writer(ctx), actor_id: ctx.actor.id.clone(), at: ctx.now, text };
            Some(tx.add_mistake_note(&m.id, &note)?)
        }
        None => None,
    };
    let ev = ctx.event(ty::MISTAKE_NOTED).work(m.work_id.as_deref()).subject(m.id.clone()).data(json!({
        "kind": m.kind,
        "detected_by": m.detected_by,
        "fix": m.fix_ref,
        "impact": m.impact_ref,
        "caused_by": m.caused_by,
        "should_catch_at": m.should_catch_at,
        "outcome": m.outcome,
        "note": n,
        "provenance": writer(ctx),
    }));
    emit(tx, ctx, ev)?;
    let joined = choose(tx, ctx, &mut m, &a.class)?;
    Ok(Recorded { mistake: show(&*tx, ctx.cfg, id)?, joined, suggested: None })
}

pub fn show(r: &dyn Reader, cfg: &Config, id: &str) -> Result<Mistake> {
    let mut m = r.mistake(id)?.ok_or_else(|| Error::not_found("mistake", id))?;
    m.notes = r.mistake_notes(id)?;
    placed(r, cfg, &cfg.layers(), m)
}

/// Where an instruction a record's session had loaded comes from, for "which source misleads agents".
pub fn source_of(loaded: &str) -> &'static str {
    if loaded.starts_with("skill:") {
        return "skill";
    }
    let name = loaded.rsplit('/').next().unwrap_or(loaded);
    match name {
        "AGENTS.md" => "agents_md",
        "CLAUDE.md" | "CLAUDE.local.md" => "claude_md",
        "MEMORY.md" => "memory",
        _ if loaded.contains("/memory/") => "memory",
        _ => "rules",
    }
}

/// A short name for a loaded instruction: the skill, or the file with its directory.
pub fn loaded_label(loaded: &str) -> String {
    if let Some(skill) = loaded.strip_prefix("skill:") {
        return format!("skill {skill}");
    }
    let path = loaded.strip_prefix("instructions:").unwrap_or(loaded);
    let parts: Vec<&str> = path.rsplit('/').take(2).collect();
    parts.into_iter().rev().collect::<Vec<_>>().join("/")
}

/// A record's sources: those of its loaded instructions, and `hook` when a hook recorded it.
fn sources(m: &Mistake) -> BTreeSet<&'static str> {
    let mut s: BTreeSet<&'static str> = m.loaded.iter().map(|l| source_of(l)).collect();
    if m.provenance == Provenance::Observed && m.signal.as_deref().is_some_and(|s| s != "flagged") {
        s.insert("hook");
    }
    s
}

pub fn context_bucket(tokens: Option<i64>) -> &'static str {
    match tokens {
        Some(t) => CONTEXT_BUCKETS.iter().find(|(_, below)| t < *below).map_or(UNKNOWN, |(name, _)| name),
        None => UNKNOWN,
    }
}

/// `mistake list` and `mistake stats` filters. Agents' claims count only with `claims`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Filter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<MistakeKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<Ts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detected_by: Option<DetectedBy>,
    /// `skill`, `agents_md`, `claude_md`, `memory`, `rules` or `hook`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Part of a loaded skill or instruction file's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loaded: Option<String>,
    #[serde(default)]
    pub claims: bool,
    /// Without one, guard hits (`prevented`) are left out (they show in `Stats::guards`) unless `guards`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    #[serde(default)]
    pub guards: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

pub fn list(r: &dyn Reader, cfg: &Config, f: &Filter) -> Result<Vec<Mistake>> {
    let q = MistakeQuery {
        kinds: f.kind.into_iter().collect(),
        provenances: if f.claims { Vec::new() } else { vec![Provenance::Observed, Provenance::Human] },
        repo: f.repo.clone(),
        detected_by: f.detected_by,
        since: f.since,
        limit: None,
    };
    let loaded = f.loaded.as_deref().map(str::to_ascii_lowercase);
    let mut out: Vec<Mistake> = r
        .mistakes(&q)?
        .into_iter()
        .filter(|m| match f.outcome {
            Some(o) => m.outcome == o,
            None => f.guards || m.outcome != Outcome::Prevented,
        })
        .filter(|m| f.class.as_deref().is_none_or(|c| m.class_id.as_deref() == Some(c)))
        .filter(|m| f.source.as_deref().is_none_or(|s| sources(m).contains(s)))
        .filter(|m| {
            loaded.as_deref().is_none_or(|l| m.loaded.iter().any(|x| loaded_label(x).to_ascii_lowercase().contains(l)))
        })
        .collect();
    if let Some(n) = f.limit {
        out.truncate(n);
    }
    let layers = cfg.layers();
    let mut placed_out = Vec::with_capacity(out.len());
    for mut m in out {
        m.notes = r.mistake_notes(&m.id)?;
        placed_out.push(placed(r, cfg, &layers, m)?);
    }
    Ok(placed_out)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Count {
    pub key: String,
    pub n: usize,
}

/// `mistake stats`: what got through first, then what was caught, then the filtered records counted by each
/// dimension, largest first (context buckets in size order); guard hits in their own section.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    pub escaped: usize,
    pub caught_before_merge: usize,
    pub total: usize,
    /// Agents' claims the counts leave out (they count with `--claims`).
    pub claims_left_out: usize,
    pub by_kind: Vec<Count>,
    pub by_repo: Vec<Count>,
    pub by_tool: Vec<Count>,
    pub by_signal: Vec<Count>,
    pub by_detected_by: Vec<Count>,
    pub by_source: Vec<Count>,
    pub by_loaded: Vec<Count>,
    pub by_context: Vec<Count>,
    /// Calls a guard, hook or permission stopped, per guard.
    pub prevented: usize,
    pub guards: Vec<Guard>,
}

/// Window for `Guard::recent` and the missing-lever count.
pub const GUARD_WINDOW: std::time::Duration = std::time::Duration::from_secs(7 * 86_400);
/// A guard that stops this many calls in `GUARD_WINDOW` with no supported path is missing a lever.
pub const LEVER_HITS: usize = 5;

/// One guard: how often it stopped a call, and the supported path, if one is recorded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Guard {
    /// `guard_key`: the signal and the guard's message without what varies per call.
    pub key: String,
    pub signal: String,
    pub hits: usize,
    /// In the last 7 days.
    pub recent: usize,
    pub last_at: Ts,
    /// The newest hit, to look at.
    pub example: String,
    /// The class holding this guard's rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_id: Option<String>,
    /// The supported path: the enforcement of its class once enforced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lever: Option<String>,
    /// `LEVER_HITS` or more in 7 days and no lever: agents lack a supported way to do what they keep trying.
    pub missing_lever: bool,
}

/// The guards that stopped calls (`prevented` records, minus the classifier's own outages), most hits first.
pub fn guards(r: &dyn Reader, cfg: &Config, f: &Filter, now: Ts) -> Result<Vec<Guard>> {
    let ms = list(r, cfg, &Filter { outcome: Some(Outcome::Prevented), limit: None, ..f.clone() })?;
    let since = now.minus(GUARD_WINDOW);
    let mut by: BTreeMap<String, Guard> = BTreeMap::new();
    for m in ms.iter().filter(|m| m.by_loom() && !is_outage(m.error_text.as_deref().unwrap_or(""))) {
        let Some(rule) = exact_rule(m) else { continue };
        let g = by.entry(rule.clone()).or_insert_with(|| Guard {
            key: rule.trim_start_matches("guard:").to_string(),
            signal: m.signal.clone().unwrap_or_default(),
            hits: 0,
            recent: 0,
            last_at: m.at,
            example: m.id.clone(),
            class_id: None,
            lever: None,
            missing_lever: false,
        });
        g.hits += 1;
        g.recent += usize::from(m.at >= since);
        if m.at > g.last_at {
            g.last_at = m.at;
            g.example = m.id.clone();
        }
    }
    let mut out = Vec::new();
    for (rule, mut g) in by {
        if let Some(c) = r.mistake_class_by_rule(&rule)? {
            g.lever = c.enforcement_ref.filter(|_| c.status == ClassStatus::Enforced);
            g.class_id = Some(c.id);
        }
        g.missing_lever = g.recent >= LEVER_HITS && g.lever.is_none();
        out.push(g);
    }
    out.sort_by(|a, b| b.recent.cmp(&a.recent).then(b.hits.cmp(&a.hits)).then(a.key.cmp(&b.key)));
    Ok(out)
}

fn counted(keys: impl Iterator<Item = String>) -> Vec<Count> {
    let mut m: BTreeMap<String, usize> = BTreeMap::new();
    for k in keys {
        *m.entry(k).or_default() += 1;
    }
    let mut out: Vec<Count> = m.into_iter().map(|(key, n)| Count { key, n }).collect();
    out.sort_by(|a, b| b.n.cmp(&a.n).then(a.key.cmp(&b.key)));
    out
}

pub fn stats(r: &dyn Reader, cfg: &Config, f: &Filter, now: Ts) -> Result<Stats> {
    let ms = list(r, cfg, &Filter { limit: None, ..f.clone() })?;
    let guards = guards(r, cfg, f, now)?;
    let claims_left_out = if f.claims {
        0
    } else {
        let q = MistakeQuery { provenances: vec![Provenance::AgentClaim], since: f.since, ..Default::default() };
        r.mistakes(&q)?.len()
    };
    let opt = |v: Option<&str>| v.unwrap_or(UNKNOWN).to_string();
    let mut by_context: Vec<Count> = CONTEXT_BUCKETS
        .iter()
        .map(|(name, _)| name.to_string())
        .chain([UNKNOWN.to_string()])
        .map(|key| Count { n: ms.iter().filter(|m| context_bucket(m.context_tokens) == key).count(), key })
        .collect();
    by_context.retain(|c| c.n > 0 || c.key != UNKNOWN);
    Ok(Stats {
        escaped: ms.iter().filter(|m| m.outcome == Outcome::Escaped).count(),
        caught_before_merge: ms.iter().filter(|m| m.outcome == Outcome::CaughtBeforeMerge).count(),
        prevented: guards.iter().map(|g| g.hits).sum(),
        guards,
        total: ms.len(),
        claims_left_out,
        by_kind: counted(ms.iter().map(|m| m.kind.to_string())),
        by_repo: counted(ms.iter().map(|m| opt(m.repo.as_deref()))),
        by_tool: counted(ms.iter().filter_map(|m| m.tool.clone())),
        by_signal: counted(ms.iter().filter_map(|m| m.signal.clone())),
        by_detected_by: counted(ms.iter().map(|m| opt(m.detected_by.map(|d| d.as_str())))),
        by_source: counted(ms.iter().flat_map(|m| sources(m).into_iter().map(str::to_string))),
        by_loaded: counted(
            ms.iter().flat_map(|m| m.loaded.iter().map(|l| loaded_label(l)).collect::<BTreeSet<_>>().into_iter()),
        ),
        by_context,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refs_must_be_checkable() {
        assert!(fix_ref("acme/acme-app#612").is_ok());
        assert!(fix_ref("3f9a2c1").is_ok());
        assert!(fix_ref("skills/loom-work/SKILL.md:40").is_ok());
        assert!(fix_ref("https://github.com/acme/x/pull/1").is_ok());
        assert_eq!(fix_ref("if I had read the skill").unwrap_err().exit, 2);
        assert_eq!(fix_ref("better prompts").unwrap_err().exit, 2);
        assert!(fix_ref("REL-3").is_err(), "a release is impact, not a fix");
        assert!(impact_ref("REL-3").is_ok());
        assert!(impact_ref("01JC0000000000000000000000").is_ok());
        assert!(impact_ref("ITEM-138").is_ok());
        assert!(impact_ref("lost an hour").is_err());
    }

    #[test]
    fn scrub_withholds_credential_lines_and_caps() {
        let text = "Exit code 1\nexport GH_TOKEN=ghp_abcdefghijklmnopqrstuvwxyz0123\nno such file";
        let s = scrub(text, TEXT_CAP);
        assert!(!s.contains("ghp_"), "{s}");
        assert!(s.starts_with("Exit code 1\n[withheld: looks like"));
        assert!(s.ends_with("no such file"));
        let long = "é".repeat(5000);
        assert!(scrub(&long, TEXT_CAP).len() <= TEXT_CAP + "…".len());
    }

    #[test]
    fn inputs_are_masked() {
        let input = json!({"command": "curl -H 'Authorization: Bearer abc123XYZ987' https://x", "description": "d"});
        let s = scrub_input(&input);
        assert!(!s.contains("abc123XYZ987"), "{s}");
        assert!(s.contains("\"description\":\"d\""));
    }

    #[test]
    fn a_guard_is_its_message_without_what_varies_per_call() {
        let key = |e: &str| guard_key("loom_guard", e);
        assert_eq!(
            key("`cargo test` is a heavy run: wrap it as `loom lock run heavy -- cargo test`."),
            key("`pnpm build` is a heavy run: wrap it as `loom lock run heavy -- pnpm build`.")
        );
        assert_eq!(
            key("Commands may not set loom's variables (LOOM_DB here): loom works out who runs each call itself."),
            "loom_guard: Commands may not set loom's variables"
        );
        assert_eq!(
            key("https://github.com/o/r/pull/852 belongs to another live session, 16abd0c7."),
            "loom_guard: … belongs to another live session …"
        );
        assert_eq!(guard_key("hook_denied", "Exit code 1\nblocked: no tag outside the lease"), "hook_denied: blocked");
        assert_eq!(
            key("loom: Not asked: D-12 looks like the same question (likeness 74) and the owner answered it 5 min ago"),
            "loom_guard: Not asked",
            "loom's own prefix is not the guard"
        );
        assert_ne!(
            key("Raw `gh pr merge` is not allowed: use the script"),
            key("Write to loom only through `loom`; x")
        );
    }

    #[test]
    fn levels_order_strongest_first() {
        assert_eq!(EnforceLevel::Test.up(), EnforceLevel::Lint);
        assert_eq!(EnforceLevel::Architecture.up(), EnforceLevel::Architecture);
        assert!(EnforceLevel::Type.at_least(EnforceLevel::Lint) && !EnforceLevel::Doc.at_least(EnforceLevel::Hook));
        assert!(EnforceLevel::Doc.is_weak() && !EnforceLevel::Skill.is_weak());
    }

    #[test]
    fn sources_and_buckets() {
        assert_eq!(source_of("skill:acme-engineering:loom-work"), "skill");
        assert_eq!(source_of("instructions:/r/app/AGENTS.md"), "agents_md");
        assert_eq!(source_of("instructions:/r/app/CLAUDE.md"), "claude_md");
        assert_eq!(source_of("instructions:/h/.claude/projects/x/memory/MEMORY.md"), "memory");
        assert_eq!(source_of("instructions:/r/app/.claude/rules/db.md"), "rules");
        assert_eq!(loaded_label("instructions:/r/app/AGENTS.md"), "app/AGENTS.md");
        assert_eq!(loaded_label("skill:loom-work"), "skill loom-work");
        assert_eq!(context_bucket(Some(49_999)), "under 50k");
        assert_eq!(context_bucket(Some(50_000)), "50k-150k");
        assert_eq!(context_bucket(Some(200_000)), "over 150k");
        assert_eq!(context_bucket(None), "unknown");
    }
}
