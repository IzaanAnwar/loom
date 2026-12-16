use clap::{Args, Subcommand};

use crate::cli::app::{App, Out};
use crate::cli::transcript;
use crate::clock::{Ts, parse_duration};
use crate::domain::model::*;
use crate::domain::ops::learning::{self, AreaStat};
use crate::domain::ops::mistake::{self, Annotation, ClassChoice, ClassRow, Enforcement, Filter, Recorded, Stats};
use crate::error::{Error, Result};
use crate::store::{Reader, RunQuery};

/// The mistake history: what went wrong, as hooks saw it or as people wrote it, for fixing repos, instructions, skills
/// and tooling. Facts and pointers into the local transcript only; agents' own accounts show as unverified claims.
#[derive(Debug, Subcommand)]
pub enum MistakeCmd {
    /// Record a mistake. With --tool-use, the record is that call as the transcript holds it (observed); without,
    /// it is your note: human from the owner, agent_claim from an agent.
    #[command(after_help = "Examples:
  loom mistake add --kind process_skip --tool-use toolu_01AbC --work CER-12 --fix app#44
  loom mistake add --kind code_defect --repo app --work CER-12 -m \"null title crashed the list\" --caused-by app#40
  loom mistake add --kind hallucination --work CER-12 -m \"claimed tests passed before running them\" --class MC-3")]
    Add(AddArgs),
    /// Add a note or a checkable field (--detected-by, --fix, --impact, --kind) to MK-n.
    Note {
        id: String,
        #[command(flatten)]
        fields: Fields,
    },
    /// Observed and human records, newest first.
    List {
        #[command(flatten)]
        filter: FilterArgs,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// What got through (escaped), then what was caught before merge, then counts by kind, repo, tool, signal, who
    /// caught it, instruction source, loaded skill or file and context size; guard hits in their own section.
    Stats {
        #[command(flatten)]
        filter: FilterArgs,
    },
    /// One record: the facts, the pointer into the transcript, and its notes (agents' under "unverified").
    Show { id: String },
    /// The mistake classes (MC-n): each with its count, escapes, enforcement level and leaks, open ones first.
    Classes {
        #[arg(long)]
        repo: Option<String>,
        /// Retired classes too.
        #[arg(long)]
        all: bool,
    },
    /// Show MC-n, or record how it is made impossible: --enforced <level> --ref <commit|file|rule>.
    Class(ClassArgs),
    /// Per repo and area, the last 30 days: escaped, caught, open classes, leaks, flaky tests; a line to quote.
    Areas {
        #[arg(long)]
        repo: Option<String>,
    },
    /// CER-487: drafts the owner's corrections opened (MD-n), the caller's session's or every one with --all.
    Drafts {
        #[arg(long)]
        all: bool,
    },
    /// Record MD-n's tool call as an observed mistake of this kind, from the transcript.
    Confirm {
        id: String,
        #[arg(long)]
        kind: MistakeKind,
    },
    /// MD-n was no mistake.
    Drop { id: String },
}

#[derive(Debug, Args)]
pub struct ClassArgs {
    pub id: String,
    /// How it is enforced now: architecture, type, lint, test, hook, skill, doc or none.
    #[arg(long)]
    pub enforced: Option<EnforceLevel>,
    /// The commit, file or hook rule that enforces it.
    #[arg(long = "ref", requires = "enforced")]
    pub reference: Option<String>,
    /// The past mistake (MK-n, in this class) the new check is shown to fail on.
    #[arg(long)]
    pub proven_by: Option<String>,
    /// It can't happen any more: the class leaves the lists.
    #[arg(long)]
    pub retire: bool,
    #[arg(long)]
    pub title: Option<String>,
    /// An area or a path glob.
    #[arg(long)]
    pub scope: Option<String>,
}

#[derive(Debug, Args)]
pub struct AddArgs {
    /// What went wrong, by kind.
    #[arg(long)]
    pub kind: MistakeKind,
    /// The tool call (its tool_use id, `toolu_…`) to record from the transcript.
    #[arg(long)]
    pub tool_use: Option<String>,
    /// The transcript holding it; default the caller's own (its run's).
    #[arg(long, requires = "tool_use")]
    pub transcript: Option<String>,
    /// Keep the 4 KB of the result around this text (a long log).
    #[arg(long = "match", requires = "tool_use")]
    pub around: Option<String>,
    /// The repo it happened in (a `[gh.repos]` key or repo name).
    #[arg(long)]
    pub repo: Option<String>,
    /// The work item it happened on (CER-n).
    #[arg(long)]
    pub work: Option<String>,
    /// When it happened (RFC 3339), for a mistake recorded later; default now.
    #[arg(long, conflicts_with = "tool_use")]
    pub at: Option<Ts>,
    #[command(flatten)]
    pub fields: Fields,
}

fn detected_by(s: &str) -> std::result::Result<DetectedBy, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "agent" | "self" | "me" => Ok(DetectedBy::Agent),
        other => other.parse().map_err(|_| {
            let all: Vec<&str> = DetectedBy::ALL.iter().map(|d| d.as_str()).collect();
            format!("{other:?} is not who caught it: one of {} (or agent for self)", all.join(", "))
        }),
    }
}

#[derive(Debug, Args)]
pub struct Fields {
    /// Who caught it: owner, reviewer, ci, hook, or self (also `agent`: the agent that made it).
    #[arg(long, value_parser = detected_by)]
    pub detected_by: Option<DetectedBy>,
    /// What changed so it can't happen again: a commit, a PR (repo#N or URL) or a file.
    #[arg(long)]
    pub fix: Option<String>,
    /// What shows the cost: a run or evidence id, a PR, REL-n, CER-n, D-n, a commit or a URL.
    #[arg(long)]
    pub impact: Option<String>,
    /// A note, stored as yours: human from the owner or a reviewer at a terminal, agent_claim from an agent.
    #[arg(short = 'm', long = "note")]
    pub note: Option<String>,
    /// Reclassify MK-n (note only).
    #[arg(long)]
    pub set_kind: Option<MistakeKind>,
    /// The merged PR that brought it in: repo#N or its URL.
    #[arg(long)]
    pub caused_by: Option<String>,
    /// A file it is in (repeat for each).
    #[arg(long = "file")]
    pub files: Vec<String>,
    /// The earliest layer (`[[layer]]` id in loom.toml) that could have caught it.
    #[arg(long)]
    pub should_catch_at: Option<String>,
    #[command(flatten)]
    pub class: ClassFlags,
}

#[derive(Debug, Args)]
pub struct ClassFlags {
    /// The class it belongs to (MC-n); `loom mistake classes` lists them.
    #[arg(long)]
    pub class: Option<String>,
    /// Start a class with this title (name the failure, not the fix) and put it in.
    #[arg(long)]
    pub new_class: Option<String>,
    /// With --new-class: an area or a path glob it covers.
    #[arg(long, requires = "new_class")]
    pub scope: Option<String>,
}

impl ClassFlags {
    pub fn choice(self) -> ClassChoice {
        ClassChoice { class: self.class, new_class: self.new_class, scope: self.scope }
    }
}

#[derive(Debug, Args)]
pub struct FilterArgs {
    #[arg(long)]
    pub kind: Option<MistakeKind>,
    #[arg(long)]
    pub repo: Option<String>,
    /// A duration back from now (7d) or an RFC 3339 time.
    #[arg(long)]
    pub since: Option<String>,
    #[arg(long)]
    pub detected_by: Option<DetectedBy>,
    /// Where the session's instructions came from: skill, agents_md, claude_md, memory, rules, or hook.
    #[arg(long)]
    pub source: Option<String>,
    /// Part of a loaded skill's or instruction file's name (loom-work, app/AGENTS.md).
    #[arg(long)]
    pub loaded: Option<String>,
    /// Count agents' claims too.
    #[arg(long)]
    pub claims: bool,
    /// escaped, caught_before_merge or prevented (guard hits); without it, guard hits are left out.
    #[arg(long)]
    pub outcome: Option<Outcome>,
    /// Only MC-n's.
    #[arg(long)]
    pub class: Option<String>,
    /// Guard hits too.
    #[arg(long, conflicts_with = "outcome")]
    pub guards: bool,
}

const SOURCES: [&str; 6] = ["skill", "agents_md", "claude_md", "memory", "rules", "hook"];

fn since(s: &str, now: Ts) -> Result<Ts> {
    match parse_duration(s) {
        Ok(d) => Ok(now.minus(d)),
        Err(_) => {
            s.parse().map_err(|_| Error::usage(format!("--since takes a duration (7d) or an RFC 3339 time: {s:?}")))
        }
    }
}

impl FilterArgs {
    fn filter(self, now: Ts, limit: Option<usize>) -> Result<Filter> {
        if let Some(s) = self.source.as_deref().filter(|s| !SOURCES.contains(s)) {
            return Err(Error::usage(format!("--source is one of {}: {s:?}", SOURCES.join(", "))));
        }
        Ok(Filter {
            kind: self.kind,
            repo: self.repo,
            since: self.since.as_deref().map(|s| since(s, now)).transpose()?,
            detected_by: self.detected_by,
            source: self.source,
            loaded: self.loaded,
            claims: self.claims,
            outcome: self.outcome,
            guards: self.guards,
            class: self.class,
            limit,
        })
    }
}

impl Fields {
    fn annotation(self) -> Annotation {
        Annotation {
            kind: self.set_kind,
            detected_by: self.detected_by,
            fix: self.fix,
            impact: self.impact,
            note: self.note,
            caused_by: self.caused_by,
            files: self.files,
            should_catch_at: self.should_catch_at,
            at: None,
            class: self.class.choice(),
        }
    }
}

/// The transcripts to look in: the one named, else the caller's run's, then its session run's.
fn transcripts(r: &dyn Reader, run_id: Option<&str>, named: Option<String>) -> Result<Vec<String>> {
    if let Some(t) = named {
        return Ok(vec![t]);
    }
    let mut out = Vec::new();
    if let Some(run) = run_id.map(|id| r.run(id)).transpose()?.flatten() {
        out.extend(run.transcript_path.clone());
        if let Some(sid) = run.session_id {
            let q = RunQuery { session_id: Some(sid), kind: Some(RunKind::Session), ..Default::default() };
            out.extend(r.runs(&q)?.into_iter().rev().find_map(|s| s.transcript_path));
        }
    }
    out.dedup();
    if out.is_empty() {
        return Err(Error::usage("no transcript known for this caller: pass --transcript <path>"));
    }
    Ok(out)
}

/// The call as the transcript holds it, with the run, work item and repo loom knows for it.
fn observed(app: &mut App, a: &AddArgs, kind: MistakeKind) -> Result<Option<Mistake>> {
    let Some(id) = a.tool_use.as_deref() else { return Ok(None) };
    observed_call(app, id, a.transcript.clone(), a.around.as_deref(), kind).map(Some)
}

/// One tool call from the caller's transcript (or `transcript`), as an observed record.
pub fn observed_call(
    app: &mut App,
    id: &str,
    transcript: Option<String>,
    around: Option<&str>,
    kind: MistakeKind,
) -> Result<Mistake> {
    let paths = app.read(|r, ctx| transcripts(r, ctx.run_id.as_deref(), transcript.clone()))?;
    let found = paths.iter().find_map(|p| transcript::find_call(p, id, around).ok().flatten().map(|c| (p.clone(), c)));
    let Some((path, call)) = found else {
        return Err(
            Error::not_found("tool call in the transcript", id).with_details(serde_json::json!({"looked_in": paths}))
        );
    };
    let cfg = app.cfg.clone();
    app.read(|r, ctx| {
        let mut m = mistake::draft(kind, Provenance::Observed, call.at.unwrap_or(ctx.now));
        m.signal = Some("flagged".into());
        let run = match (&call.agent_id, &call.session_id) {
            (Some(agent), _) => r.run_by_agent(agent)?,
            (None, Some(sid)) => {
                let q = RunQuery { session_id: Some(sid.clone()), kind: Some(RunKind::Session), ..Default::default() };
                r.runs(&q)?.pop()
            }
            _ => None,
        };
        m.run_id = run.as_ref().map(|r| r.id.clone());
        m.work_id = run.and_then(|r| r.work_id);
        m.session_id = call.session_id.clone();
        m.agent_id = call.agent_id.clone();
        m.repo = call.cwd.as_deref().and_then(|d| cfg.gh.repo_for_path(d));
        m.cwd = call.cwd.clone();
        m.git_branch = call.git_branch.clone();
        m.tool = Some(call.tool.clone());
        m.tool_input = Some(mistake::scrub_input(&call.input));
        m.exit_code = call.exit_code;
        m.is_error = call.is_error;
        m.error_text = call.result.clone();
        m.loaded = call.loaded.clone();
        m.context_tokens = call.context_tokens;
        m.transcript_path = Some(path.clone());
        m.transcript_ref = Some(format!("{id} line {}", call.line));
        Ok(m)
    })
}

/// Mistakes near `m` by meaning, from search's vectors, when `loom serve` can embed its text; else none.
fn near(app: &App, m: &Mistake) -> Vec<(String, f32)> {
    use crate::search::sock;
    use crate::store::search::{Scope, SearchDb};
    let mut text = m.error_text.as_deref().map(|e| e.lines().take(3).collect::<Vec<_>>().join(" ")).unwrap_or_default();
    for n in &m.notes {
        text.push(' ');
        text.push_str(&n.text);
    }
    if text.trim().is_empty() {
        return Vec::new();
    }
    let Ok(v) = sock::query_vector(&sock::path(app.db.path()), &text) else { return Vec::new() };
    let Ok(db) = SearchDb::open(app.db.path(), true) else { return Vec::new() };
    let scope = Scope { kinds: vec!["mistake".into()], ..Default::default() };
    let Ok(hits) = db.nearest(&v, &scope, 20, NEAR_AT) else { return Vec::new() };
    let Ok(docs) = db.docs(&hits.iter().map(|h| h.doc_id).collect::<Vec<_>>()) else { return Vec::new() };
    let mut out: Vec<(String, f32)> = Vec::new();
    for h in hits {
        let Some(id) = docs.iter().find(|d| d.id == h.doc_id).and_then(|d| d.key.strip_prefix("mistake:")) else {
            continue;
        };
        if id != m.id && !out.iter().any(|(x, _)| x == id) {
            out.push((id.to_string(), h.cos));
        }
    }
    out
}

/// The cosine a mistake must be from another to suggest the other's class. Not calibrated on real pairs yet: few
/// mistakes have classes.
const NEAR_AT: f32 = 0.85;

fn recorded_text(r: &Recorded, verb: &str) -> String {
    let m = &r.mistake;
    let mut t = format!("{verb} {} ({}, {}, {}).", m.id, m.kind, m.provenance, m.outcome.as_str().replace('_', " "));
    if let Some(j) = &r.joined {
        t.push_str(&format!("\nIn {}", j.class_id));
        if j.leak {
            t.push_str(": a leak, the class was enforced; it is open again and needs a stronger check");
        }
        if let Some(w) = &j.opened {
            t.push_str(&format!(". Second weakly enforced mistake: opened {w} to make it impossible"));
        }
    } else if let Some(s) = &r.suggested {
        t.push_str(&format!(
            "\nLooks like {} \"{}\" ({}): `loom mistake note {} --class {}`, or --new-class \"<title>\".",
            s.class_id, s.title, s.why, m.id, s.class_id
        ));
    }
    t
}

pub fn run(app: &mut App, cmd: MistakeCmd) -> Result<Out> {
    match cmd {
        MistakeCmd::Add(a) => {
            let kind = a.kind;
            let seen = observed(app, &a, kind)?;
            let (repo, work) = (a.repo.clone(), a.work.clone());
            let ann = Annotation { at: a.at, ..a.fields.annotation() };
            let mut rec = app.write(Source::Cli, |tx, ctx| {
                if let Some(w) = &work {
                    crate::domain::ops::need_work(&*tx, w)?;
                }
                mistake::add(tx, ctx, kind, seen, repo, work, &ann)
            })?;
            if rec.joined.is_none() {
                let near = near(app, &rec.mistake);
                rec.suggested = app.read(|r, _| mistake::suggest(r, &rec.mistake, &near))?;
            }
            Out::new(&rec, recorded_text(&rec, "Recorded"))
        }
        MistakeCmd::Note { id, fields } => {
            let ann = fields.annotation();
            let rec = app.write(Source::Cli, |tx, ctx| mistake::note(tx, ctx, &id, &ann))?;
            Out::new(&rec, format!("{}\n{}", recorded_text(&rec, "Noted"), show_text(&rec.mistake)))
        }
        MistakeCmd::List { filter, limit } => {
            let ms = app.read(|r, ctx| mistake::list(r, ctx.cfg, &filter.filter(ctx.now, Some(limit))?))?;
            let text = if ms.is_empty() {
                "No mistakes recorded (observed or human) for that filter.".to_string()
            } else {
                ms.iter().map(list_line).collect::<Vec<_>>().join("\n")
            };
            Out::new(&ms, text)
        }
        MistakeCmd::Stats { filter } => {
            let s = app.read(|r, ctx| mistake::stats(r, ctx.cfg, &filter.filter(ctx.now, None)?, ctx.now))?;
            Out::new(&s, stats_text(&s))
        }
        MistakeCmd::Show { id } => {
            let m = app.read(|r, ctx| mistake::show(r, ctx.cfg, &id))?;
            Out::new(&m, show_text(&m))
        }
        MistakeCmd::Classes { repo, all } => {
            let rows = app.read(|r, _| mistake::classes(r, repo.as_deref(), all))?;
            let text = if rows.is_empty() {
                "No mistake classes yet: put a record in one with `loom mistake note MK-n --new-class \"<title>\"`."
                    .to_string()
            } else {
                rows.iter().map(class_text).collect::<Vec<_>>().join("\n")
            };
            Out::new(&rows, text)
        }
        MistakeCmd::Class(a) => {
            let e = Enforcement {
                level: a.enforced,
                reference: a.reference,
                proven_by: a.proven_by,
                retire: a.retire,
                title: a.title,
                scope: a.scope,
            };
            let show_only =
                e.level.is_none() && !e.retire && e.title.is_none() && e.scope.is_none() && e.proven_by.is_none();
            let row = if show_only {
                app.read(|r, _| {
                    let c = r.mistake_class(&a.id)?.ok_or_else(|| Error::not_found("mistake class", &a.id))?;
                    mistake::class_row(r, c)
                })?
            } else {
                app.write(Source::Cli, |tx, ctx| {
                    let c = mistake::set_class(tx, ctx, &a.id, &e)?;
                    mistake::class_row(&*tx, c)
                })?
            };
            Out::new(&row, class_text(&row))
        }
        MistakeCmd::Areas { repo } => {
            let rows = app.read(|r, ctx| learning::areas(r, repo.as_deref(), ctx.now))?;
            let text = if rows.is_empty() {
                "Nothing recorded in the last 30 days.".to_string()
            } else {
                rows.iter().map(|a: &AreaStat| a.line.clone()).collect::<Vec<_>>().join("\n")
            };
            Out::new(&rows, text)
        }
        MistakeCmd::Drafts { all } => {
            use crate::domain::ops::correction;
            let drafts = app.read(|r, ctx| correction::open(r, if all { None } else { ctx.session_id.as_deref() }))?;
            let text = if drafts.is_empty() {
                "No open drafts.".to_string()
            } else {
                drafts
                    .iter()
                    .map(|d| format!("{} {} {} after \"{}\" ({})", d.id, d.tool, d.tool_use_id, d.phrase, d.at))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            Out::new(&drafts, text)
        }
        MistakeCmd::Confirm { id, kind } => {
            use crate::domain::ops::correction;
            let d = app.read(|r, _| correction::need(r, &id))?;
            let seen = observed_call(app, &d.tool_use_id, None, None, kind)?;
            let ann = Annotation { detected_by: Some(DetectedBy::Owner), ..Default::default() };
            let rec = app.write(Source::Cli, |tx, ctx| {
                let rec = mistake::add(tx, ctx, kind, Some(seen), None, None, &ann)?;
                correction::close(tx, ctx, &d.id, Some(&rec.mistake.id))?;
                Ok(rec)
            })?;
            Out::new(&rec, recorded_text(&rec, "Recorded"))
        }
        MistakeCmd::Drop { id } => {
            app.write(Source::Cli, |tx, ctx| crate::domain::ops::correction::close(tx, ctx, &id, None))?;
            Out::new(&serde_json::json!({"dropped": id}), format!("{id} dropped: no mistake"))
        }
    }
}

fn class_text(c: &ClassRow) -> String {
    let k = &c.class;
    let mut line = format!(
        "{:<6} {:<8} {:<12} {:>2} seen ({} escaped, {} caught{})  {}",
        k.id,
        k.status.as_str(),
        k.level.as_str(),
        c.count,
        c.escaped,
        c.caught,
        if c.prevented > 0 { format!(", {} stopped", c.prevented) } else { String::new() },
        k.title
    );
    let mut more = Vec::new();
    more.extend(k.repo.clone());
    more.extend(k.enforcement_ref.as_ref().map(|r| format!("ref {r}")));
    more.extend(k.proven_by.as_ref().map(|p| format!("proven by {p}")));
    more.extend(k.work_id.as_ref().map(|w| format!("item {w}")));
    if !c.leaks.is_empty() {
        more.push(format!("leaked {} (next: {} or stronger)", c.leaks.join(", "), k.min_level));
    }
    more.extend(c.last_seen.map(|t| format!("last {}", t.to_string().get(..10).unwrap_or(""))));
    if !more.is_empty() {
        line.push_str(&format!("\n       {}", more.join(" · ")));
    }
    line
}

fn first_line(s: &str, n: usize) -> String {
    let line = s.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    let mut out: String = line.chars().take(n).collect();
    if line.chars().count() > n {
        out.push('…');
    }
    out
}

fn list_line(m: &Mistake) -> String {
    let what = m
        .error_text
        .as_deref()
        .map(|e| first_line(e, 90))
        .or_else(|| m.notes.first().map(|n| first_line(&n.text, 90)))
        .unwrap_or_default();
    format!(
        "{:<6} {}  {:<20} {:<11} {:<18} {:<8} {}",
        m.id,
        m.at.to_string().get(..16).unwrap_or(""),
        m.kind,
        m.provenance,
        m.repo.as_deref().unwrap_or("-"),
        m.tool.as_deref().unwrap_or("-"),
        what
    )
}

fn show_text(m: &Mistake) -> String {
    let mut out = vec![format!(
        "{} {} · {}{} · {}",
        m.id,
        m.kind,
        m.provenance,
        m.signal.as_deref().map(|s| format!(" ({s})")).unwrap_or_default(),
        m.at
    )];
    if m.provenance == Provenance::AgentClaim {
        out.push("Agent's claim (unverified): an agent wrote this record; nothing here was observed.".into());
    }
    let mut where_ = Vec::new();
    where_.extend(m.repo.clone());
    where_.extend(m.cwd.clone());
    match (&m.git_branch, &m.git_head) {
        (Some(b), Some(h)) => where_.push(format!("{b} @ {}", &h[..h.len().min(10)])),
        (Some(b), None) => where_.push(b.clone()),
        (None, Some(h)) => where_.push(h.clone()),
        _ => {}
    }
    if !where_.is_empty() {
        out.push(format!("Where: {}", where_.join("  ")));
    }
    let mut who = Vec::new();
    who.extend(m.session_id.as_ref().map(|s| format!("session {s}")));
    who.extend(m.agent_id.as_ref().map(|a| format!("agent {a}")));
    who.extend(m.run_id.as_ref().map(|r| format!("run {r}")));
    who.extend(m.work_id.clone());
    if !who.is_empty() {
        out.push(format!("Who: {}", who.join("  ")));
    }
    if let Some(t) = &m.tool {
        let exit = m.exit_code.map(|c| format!("  exit {c}")).unwrap_or_default();
        let err = if m.is_error == Some(true) { "  error" } else { "" };
        out.push(format!("Tool: {t}{exit}{err}"));
    }
    if let Some(i) = &m.tool_input {
        out.push(format!("Input: {i}"));
    }
    if let Some(e) = &m.error_text {
        out.push("Result:".into());
        out.extend(e.lines().map(|l| format!("  {l}")));
    }
    if !m.loaded.is_empty() {
        let names: Vec<String> = m.loaded.iter().map(|l| mistake::loaded_label(l)).collect();
        out.push(format!("Loaded: {}", names.join(", ")));
    }
    if let Some(t) = m.context_tokens {
        out.push(format!("Context: {t} tokens ({})", mistake::context_bucket(Some(t))));
    }
    let pointer: Vec<String> = [m.transcript_path.clone(), m.transcript_ref.as_ref().map(|r| format!("({r})"))]
        .into_iter()
        .flatten()
        .collect();
    if !pointer.is_empty() {
        out.push(format!("Transcript: {}", pointer.join(" ")));
    }
    let mut checks = Vec::new();
    checks.extend(m.detected_by.map(|d| format!("detected by {d}")));
    checks.extend(m.fix_ref.as_ref().map(|f| format!("fix {f}")));
    checks.extend(m.impact_ref.as_ref().map(|i| format!("impact {i}")));
    checks.push(format!("outcome {}", m.outcome));
    checks.extend(m.caught_at.as_ref().map(|l| format!("caught at {l}")));
    checks.extend(m.should_catch_at.as_ref().map(|l| format!("should catch at {l}")));
    checks.extend(m.class_id.as_ref().map(|c| format!("class {c}{}", if m.leak { " (leak)" } else { "" })));
    checks.extend(m.caused_by.as_ref().map(|c| format!("caused by {c}")));
    if !checks.is_empty() {
        out.push(checks.join("  "));
    }
    let notes = |p: Provenance| -> Vec<String> {
        m.notes.iter().filter(|n| n.provenance == p).map(|n| format!("  {} {}: {}", n.at, n.actor_id, n.text)).collect()
    };
    let human = notes(Provenance::Human);
    if !human.is_empty() {
        out.push("Notes (human):".into());
        out.extend(human);
    }
    let claims = notes(Provenance::AgentClaim);
    if !claims.is_empty() {
        out.push("Agent's claim (unverified):".into());
        out.extend(claims);
    }
    out.join("\n")
}

fn stats_text(s: &Stats) -> String {
    let mut out = vec![
        format!("Escaped (got past merge): {}", s.escaped),
        format!("Caught before merge: {}", s.caught_before_merge),
        format!(
            "{} mistake(s), observed and human{}",
            s.total,
            if s.claims_left_out > 0 {
                format!("; {} agent claim(s) left out (--claims)", s.claims_left_out)
            } else {
                String::new()
            }
        ),
    ];
    for (title, counts) in [
        ("Kind", &s.by_kind),
        ("Repo", &s.by_repo),
        ("Tool", &s.by_tool),
        ("Signal", &s.by_signal),
        ("Detected by", &s.by_detected_by),
        ("Instruction source", &s.by_source),
        ("Loaded", &s.by_loaded),
        ("Context", &s.by_context),
    ] {
        if counts.is_empty() {
            continue;
        }
        let parts: Vec<String> = counts.iter().take(12).map(|c| format!("{} {}", c.key, c.n)).collect();
        out.push(format!("{title}: {}", parts.join(", ")));
    }
    if !s.guards.is_empty() {
        out.push(format!("Guards ({} calls stopped; not mistakes):", s.prevented));
        for g in s.guards.iter().take(10) {
            let lever = match (&g.lever, g.missing_lever) {
                (Some(l), _) => format!("supported path {l}"),
                (None, true) => "no supported path: build the lever".to_string(),
                (None, false) => "no supported path recorded".to_string(),
            };
            out.push(format!("  {:>3} ({} in 7d)  {}  · {lever}", g.hits, g.recent, g.key));
        }
    }
    out.join("\n")
}
