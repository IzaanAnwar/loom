//! `work decompose --suggest`: reads the item's repo from its local clone (files and history as of the clone's last
//! fetch) and the open branches loom knows, then `ops::lanes` judges the split.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::cli::app::{App, Out};
use crate::domain::input::PlanFile;
use crate::domain::model::RunKind;
use crate::domain::ops::lanes::{self, Commit};
use crate::domain::ops::{live_states, need_work, overlap};
use crate::error::{Error, Result};
use crate::store::{PrQuery, RunQuery, WorkQuery};

const HISTORY: &str = "400";

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out =
        Command::new("git").arg("-C").arg(dir).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `git log --name-only` with a record separator before each commit's author and subject.
fn parse_log(text: &str) -> Vec<Commit> {
    text.split('\u{1e}')
        .filter(|c| !c.trim().is_empty())
        .filter_map(|c| {
            let mut lines = c.lines();
            let (author, subject) = lines.next()?.split_once('\u{1f}')?;
            let files = lines.map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
            Some(Commit { subject: subject.to_string(), author: author.to_string(), files })
        })
        .collect()
}

pub fn suggest(app: &mut App, id: &str, plan: Option<&PlanFile>) -> Result<Out> {
    let work = app.read(|r, _| need_work(r, id))?;
    let repo = work.repo.as_deref().and_then(|r| app.cfg.gh.resolve_service(r).map(|(_, n)| n)).ok_or_else(|| {
        Error::usage(format!("{id} names no repo in loom.toml [gh.repos]; set one with `loom work edit`"))
    })?;
    let dir = app.cfg.gh.clone_dir(&repo)?;
    let line = ["origin/release", "origin/main", "HEAD"]
        .into_iter()
        .find(|r| git(&dir, &["rev-parse", "--verify", "-q", r]).is_some())
        .ok_or_else(|| Error::usage(format!("no clone of {repo} at {}", dir.display())))?;
    let tree: Vec<String> =
        git(&dir, &["ls-tree", "-r", "--name-only", line]).unwrap_or_default().lines().map(str::to_string).collect();
    let log = git(&dir, &["log", "-n", HISTORY, "--no-merges", "--name-only", "--format=%x1e%an%x1f%s", line])
        .unwrap_or_default();
    let history = parse_log(&log);
    let open: Vec<(String, BTreeSet<String>)> = app.read(|r, ctx| {
        let sides = overlap::sides(r, ctx)?;
        Ok(sides
            .get(repo.as_str())
            .map(|v| {
                v.iter()
                    .map(|s| {
                        let who = s.holder.as_deref().map(|h| format!(" ({h})")).unwrap_or_default();
                        (format!("{}{who}", s.pr_label.clone().unwrap_or_else(|| s.branch.clone())), s.files.clone())
                    })
                    .collect()
            })
            .unwrap_or_default())
    })?;
    let (children, branch_files, free_slots) = app.read(|r, ctx| {
        let files_of = |work_id: &str| -> Result<Vec<String>> {
            let q = PrQuery { work_id: Some(work_id.to_string()), ..Default::default() };
            let mut out: Vec<String> = r.prs(&q)?.into_iter().flat_map(|p| p.detail.files).collect();
            out.sort();
            out.dedup();
            Ok(out)
        };
        let mut children = Vec::new();
        let q = WorkQuery { parent_id: Some(work.id.clone()), ..Default::default() };
        for c in r.works(&q)?.into_iter().filter(|c| !c.stage.is_terminal()) {
            children.push((c.id.clone(), c.title.clone(), files_of(&c.id)?));
        }
        let live = r.runs(&RunQuery { kind: Some(RunKind::Builder), states: live_states(), ..Default::default() })?;
        let limit = crate::domain::ops::capacity::Pool::Shared.limit(r, ctx)?;
        let free = limit.map_or(u32::MAX, |l| l.saturating_sub(live.len() as u32));
        Ok((children, files_of(&work.id)?, free))
    })?;
    let keys = app.item_keys()?;
    let s = lanes::suggest(&lanes::Input {
        work_id: &work.id,
        title: &work.title,
        body: &work.body_md,
        repo: Some(&repo),
        keys: &keys,
        tree: &tree,
        history: &history,
        plan,
        open: &open,
        children: &children,
        branch_files: &branch_files,
        free_slots: Some(free_slots),
    });
    let mut text = vec![format!("{} lanes for {} from {} ({repo} on {line}):", s.lanes.len(), s.work_id, s.from)];
    for l in &s.lanes {
        let paths: Vec<&str> = l.paths.iter().take(3).map(String::as_str).collect();
        let more = if l.paths.len() > 3 { format!(" +{}", l.paths.len() - 3) } else { String::new() };
        text.push(format!("- {} {} ({}{more})", l.key, l.title, paths.join(", ")));
        if !l.open.is_empty() {
            text.push(format!("    open on these files now: {}", l.open.join(", ")));
        }
    }
    for x in &s.shared {
        text.push(format!("! {} and {} both touch {}: {}", x.a, x.b, x.files.join(", "), x.advice));
    }
    for x in &s.coupled {
        text.push(format!("~ {}: {}", x.files.join("; "), x.advice));
    }
    if let Some(f) = &s.fits {
        text.push(f.clone());
    }
    text.push(format!(
        "`--json` has the plan.toml to edit, then `loom work decompose {} --plan plan.toml --propose`.",
        s.work_id
    ));
    Out::new(&s, text.join("\n"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_git_log() {
        let t = "\u{1e}Owner\u{1f}ITEM-158: search\n\nloom/src/a.rs\nweb/b.ts\n\u{1e}Ana\u{1f}fix\n\nx.go\n";
        let c = super::parse_log(t);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].files, vec!["loom/src/a.rs", "web/b.ts"]);
        assert_eq!(c[1].author, "Ana");
    }
}
