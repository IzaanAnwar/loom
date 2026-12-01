use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use clap::Subcommand;

use crate::cli::app::{App, Out, read_text};
use crate::domain::model::Source;
use crate::domain::ops::review::{self, Profile};
use crate::domain::ops::{self, repo_rules, reviewer};
use crate::error::{Error, Result};

#[derive(Debug, Subcommand)]
pub enum ReviewCmd {
    /// The reviewer's brief for a PR: its risk tier from the changed files and only the profile lines that apply.
    Brief {
        /// The PR: URL, owner/name#N or <repo key>#N.
        pr: String,
    },
    /// The rules the hooks keep in an agent's context for the repo at DIR (CER-314): its "how we work", the
    /// profile lines for each --path, its project skills and DESIGN.md. A builder brief lists them.
    Rules {
        dir: PathBuf,
        /// A file the change touches, relative to the repo (repeat for each).
        #[arg(long = "path")]
        paths: Vec<String>,
    },
    /// A repo's effective review profile, every line with its source; every repo when left out.
    Show { repo: Option<String> },
    /// The reviewer eval sets, as data for a runner: escaped code defects (the PR that caused each and its fix) and
    /// merged PRs with no defect for 30 days. loom doesn't run reviewers; report a run with `review score`.
    Eval,
    /// Record a reviewer run over the eval sets as review_eval evidence on the item that changed the reviewer.
    Score {
        #[arg(long)]
        work: String,
        /// The model or skill version scored.
        #[arg(long)]
        reviewer: String,
        /// Escaped bugs it flagged, as N/M.
        #[arg(long)]
        escaped: String,
        /// Clean PRs it raised a blocker or should on, as N/M.
        #[arg(long)]
        clean: String,
        /// The run's tokens, when the runner reports them (measured, never a limit).
        #[arg(long)]
        tokens: Option<u64>,
        #[arg(long = "ref")]
        reference: Option<String>,
    },
    /// One round by the configured second-model reviewer (`[review.external]`): exit 0 with the review in OUT; exit
    /// 3 when none is configured, its model is unavailable or it ran past its timeout, so the round goes to a fresh
    /// Claude subagent; exit 1 on any other failure, which is never an approval.
    External {
        #[arg(long)]
        brief: PathBuf,
        /// The repo or worktree it reviews, read-only.
        #[arg(long)]
        repo: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// The owner sets a repo's board layer (repos with no REVIEW.md), a new version; an empty file clears it.
    Set {
        repo: String,
        #[arg(short = 'f', long)]
        file: PathBuf,
        #[arg(long)]
        why: Option<String>,
    },
}

pub fn run(app: &mut App, cmd: ReviewCmd) -> Result<Out> {
    match cmd {
        ReviewCmd::Brief { pr } => {
            let b = app.read(|r, ctx| review::brief(r, ctx.cfg, &pr))?;
            let text = review::brief_text(&b);
            Out::new(&b, text)
        }
        ReviewCmd::Rules { dir, paths } => {
            let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
            let root = repo_rules::repo_root(&dir)
                .ok_or_else(|| Error::usage(format!("{} is not in a git repo", dir.display())))?;
            let name = app
                .cfg
                .gh
                .repo_for_path(&root.display().to_string())
                .unwrap_or_else(|| root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
            let tree = review::RepoTree::at(&root);
            let rules = repo_rules::load(&tree, &name);
            let cap = app.read(|r, ctx| ops::settings::count(r, ctx.cfg, "rules.reinject_chars"))? as usize;
            let packet = repo_rules::packet(&rules, &repo_rules::path_lines(&tree, &paths), cap);
            let v = serde_json::json!({
                "repo": rules.name, "root": root, "files": rules.files, "skills": rules.skills,
                "skill_dirs": rules.skill_dirs, "packet": packet,
            });
            let text = if packet.is_empty() { format!("{name} has no rules files or project skills.") } else { packet };
            Out::new(&v, text)
        }
        ReviewCmd::Show { repo: Some(repo) } => {
            let key = review::key_of(&app.cfg, &repo)?;
            let edits = app.read(|r, _| review::edits(r, &key))?;
            let p = review::profile(&app.cfg, &key, edits)?;
            let text = profile_text(&p);
            Out::new(&p, text)
        }
        ReviewCmd::Show { repo: None } => {
            let edits = app.read(|r, _| review::all_edits(r))?;
            let all = review::profiles(&app.cfg, edits);
            let text = all.iter().map(summary).collect::<Vec<_>>().join("\n");
            Out::new(&all, format!("{text}\n`loom review show <repo>` prints one profile."))
        }
        ReviewCmd::Eval => {
            let sets = app.read(|r, ctx| reviewer::eval_sets(r, ctx.cfg, ctx.now))?;
            let text = format!(
                "{} escaped bugs (PR that caused it, its fix) and {} clean PRs (merged 30+ days, no defect). `--json` has                  them; run the reviewer on each PR's merged head, then `loom review score --work CER-n --reviewer R                  --escaped N/M --clean N/M [--tokens T]`.",
                sets.escaped.len(),
                sets.clean.len()
            );
            Out::new(&sets, text)
        }
        ReviewCmd::Score { work, reviewer: who, escaped, clean, tokens, reference } => {
            let (escaped_caught, escaped) = ratio(&escaped)?;
            let (clean_flagged, clean) = ratio(&clean)?;
            let s = reviewer::Score { reviewer: who, escaped_caught, escaped, clean_flagged, clean, tokens };
            let e = app.write(Source::Cli, |tx, ctx| reviewer::record(tx, ctx, &work, &s, reference.as_deref()))?;
            Out::new(
                &e,
                format!(
                    "{}: {} caught {escaped_caught} of {escaped} escaped bugs, flagged {clean_flagged} of {clean} clean PRs                      ({})",
                    e.work_id, s.reviewer, e.id
                ),
            )
        }
        ReviewCmd::External { brief, repo, out } => external(&app.cfg.review.external, &brief, &repo, &out),
        ReviewCmd::Set { repo, file, why } => {
            let body = read_text(&file)?;
            let e = app.write(Source::Cli, |tx, ctx| review::set(tx, ctx, &repo, &body, why.as_deref()))?;
            Out::new(&e, format!("{repo}: board layer v{} saved", e.version))
        }
    }
}

const NO_REVIEWER: &str = "review this round with a fresh Claude subagent, read-only";

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The configured command line with its placeholders filled, each value quoted for the shell.
fn external_line(x: &review::ExternalReviewer, brief: &Path, repo: &Path, out: &Path) -> String {
    let q = |p: &Path| shell_quote(&p.display().to_string());
    let values = [("{brief}", q(brief)), ("{repo}", q(repo)), ("{out}", q(out)), ("{model}", shell_quote(&x.model))];
    // One pass, so a value that contains a placeholder (a path named `{out}`) is never filled again.
    let mut line = String::new();
    let mut rest = x.command.as_str();
    while let Some(at) = rest.find('{') {
        line.push_str(&rest[..at]);
        rest = &rest[at..];
        match values.iter().find(|(k, _)| rest.starts_with(k)) {
            Some((k, v)) => {
                line.push_str(v);
                rest = &rest[k.len()..];
            }
            None => {
                line.push('{');
                rest = &rest[1..];
            }
        }
    }
    line.push_str(rest);
    line
}

fn external(x: &review::ExternalReviewer, brief: &Path, repo: &Path, out: &Path) -> Result<Out> {
    if x.command.trim().is_empty() {
        return Err(Error::refused(format!(
            "no external reviewer is configured ([review.external] command): {NO_REVIEWER}"
        )));
    }
    if std::fs::metadata(brief).map(|m| m.len()).unwrap_or(0) == 0 {
        return Err(Error::usage(format!("empty or missing brief {}", brief.display())));
    }
    let deadline = crate::clock::parse_duration(&x.timeout)?;
    let _ = std::fs::remove_file(out);
    let mut cmd = Command::new("sh");
    cmd.arg("-c")
        .arg(external_line(x, brief, repo, out))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::sys::own_group(&mut cmd);
    super::lock::forward_signals();
    let child = cmd.spawn().map_err(|e| Error::internal(format!("cannot run sh: {e}")))?;
    let (status, stdout, stderr) = wait_or_kill(child, deadline)?;
    let Some(status) = status else {
        return Err(Error::new(
            crate::error::ErrorCode::Timeout,
            format!("the external reviewer ran past {} and was stopped: {NO_REVIEWER}", x.timeout),
        ));
    };
    let last = |s: &str| s.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
    if status.code() == Some(3) {
        return Err(Error::refused(format!("the external reviewer is unavailable ({}): {NO_REVIEWER}", last(&stderr))));
    }
    let wrote = std::fs::metadata(out).map(|m| m.len() > 0).unwrap_or(false);
    if !status.success() || !wrote {
        return Err(Error::internal(format!(
            "the external reviewer failed ({status}, {}); this is not an approval",
            if wrote { last(&stderr) } else { "no review written".into() }
        )));
    }
    let said = last(&stdout);
    Out::new(
        &serde_json::json!({"out": out, "model": x.model, "said": said}),
        format!("Review in {}. {said}", out.display()),
    )
}

/// The child's exit status and output, or no status when `deadline` passed and its whole process group was killed.
fn wait_or_kill(
    mut child: std::process::Child,
    deadline: Duration,
) -> Result<(Option<std::process::ExitStatus>, String, String)> {
    let drain = |p: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = p {
                let _ = p.read_to_end(&mut buf);
            }
            String::from_utf8_lossy(&buf).into_owned()
        })
    };
    let out = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>));
    let err = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>));
    let started = Instant::now();
    let status = loop {
        match child.try_wait().map_err(|e| Error::internal(e.to_string()))? {
            Some(s) => break Some(s),
            None if started.elapsed() >= deadline => {
                crate::sys::stop_group(child.id(), crate::sys::KILL);
                let _ = child.wait();
                break None;
            }
            None => {
                // A signal to loom (Ctrl-C, a stopped background task) goes to the reviewer and its children.
                let sig = super::lock::pending_signal();
                if sig != 0 {
                    crate::sys::stop_group(child.id(), sig);
                }
                std::thread::sleep(Duration::from_millis(50))
            }
        }
    };
    Ok((status, out.join().unwrap_or_default(), err.join().unwrap_or_default()))
}

fn layer_word(p: &Profile) -> String {
    match p.layer {
        Some(review::Layer::Repo) => "REVIEW.md".to_string(),
        Some(review::Layer::Board) => format!("board v{}", p.edits.len()),
        _ => "default only".to_string(),
    }
}

fn summary(p: &Profile) -> String {
    let files = if p.no_clone { "no clone".to_string() } else { p.files.join(", ") };
    format!("{:<12} {:<12} {}", p.repo, layer_word(p), files)
}

fn profile_text(p: &Profile) -> String {
    let mut out = vec![format!("{} ({}): {}", p.repo, p.name, layer_word(p))];
    for s in &p.sections {
        let heading = if s.heading.is_empty() { "Notes" } else { &s.heading };
        out.push(format!("\n## {heading}  [{}]", s.source));
        for l in &s.lines {
            let mut scope = Vec::new();
            if let Some(t) = l.tier {
                scope.push(t.as_str().to_string());
            }
            if !l.paths.is_empty() {
                scope.push("when the PR changes these paths".to_string());
            }
            let scope = if scope.is_empty() { String::new() } else { format!("   ({})", scope.join("; ")) };
            out.push(format!("{}{scope}", l.text));
        }
    }
    if !p.editable {
        out.push("\nThe repo has REVIEW.md: change it with a PR.".to_string());
    }
    out.join("\n")
}

fn ratio(s: &str) -> Result<(u32, u32)> {
    let bad = || Error::usage(format!("{s:?} is not N/M"));
    let (a, b) = s.split_once('/').ok_or_else(bad)?;
    Ok((a.trim().parse().map_err(|_| bad())?, b.trim().parse().map_err(|_| bad())?))
}

// Its one test runs `sh` in a process group: Unix only.
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn reviewer(command: &str, timeout: &str) -> review::ExternalReviewer {
        review::ExternalReviewer { command: command.into(), model: "m-1".into(), timeout: timeout.into() }
    }

    #[test]
    fn the_external_reviewer_is_optional_and_never_approves_by_failing() {
        let dir = std::env::temp_dir().join(format!("loom-review-external-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let brief = dir.join("it's a brief.md");
        std::fs::write(&brief, "Review only.\n").unwrap();
        let out = dir.join("out.md");
        let run = |cmd: &str, timeout: &str| external(&reviewer(cmd, timeout), &brief, &dir, &out);
        let err = |cmd: &str, timeout: &str| run(cmd, timeout).err().expect("an error");

        let none = err(" ", "30m");
        assert_eq!(none.exit, 3, "unset: a fresh Claude subagent reviews");
        let ok = run("cat {brief} > {out}; echo model={model}", "30m").unwrap();
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "Review only.\n", "a quote in a path stays one argument");
        assert!(ok.text.ends_with("model=m-1"), "{}", ok.text);
        assert_eq!(err("echo 'usage limit' >&2; exit 3", "30m").exit, 3, "model unavailable");
        assert_eq!(err("true", "30m").exit, 1, "no review written is a failure, not an approval");
        assert_eq!(err("echo x > {out}; exit 2", "30m").exit, 1);
        let started = Instant::now();
        let slow = err("sleep 30; echo late > {out}", "1s");
        assert_eq!(slow.exit, 3, "{}", slow.message);
        assert!(started.elapsed() < Duration::from_secs(10), "killed at the deadline with its children");
        let tricky = review::ExternalReviewer { model: "{out}".into(), ..reviewer("run {model} {brief}", "1m") };
        assert_eq!(external_line(&tricky, Path::new("/b"), Path::new("/r"), Path::new("/o")), "run '{out}' '/b'");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
