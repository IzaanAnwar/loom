//! WI-4: releases.

use std::path::PathBuf;

use clap::Subcommand;

use crate::cli::app::{App, Out};
use crate::domain::model::Source;
use crate::error::{Error, Result};
use crate::gh::release::{self, Shipped};

#[derive(Debug, Subcommand)]
pub enum ReleaseCmd {
    /// Record a prod release; the shipped work comes from `git log <prev>..<tag>` in local clones.
    #[command(after_help = "Examples:
  loom release record --tag app=rel-v1.4.0
  loom release record --tag app=rel-v1.4.0 --tag api=rel-v2.1.3
  loom release record --tag app=rel-v1.3.9..rel-v1.4.0   (names the previous tag)")]
    Record {
        /// key=tag, e.g. cm=rel-v0.1.18 (repeatable). The previous tag is the newest lower one recorded as
        /// released for the key, else the highest lower version with the same prefix; key=prev..tag names it.
        /// A tag is recorded once: re-recording a release's tags adds the work it missed.
        #[arg(long = "tag", required = true)]
        tags: Vec<String>,
    },
    /// The recorded releases, newest first: tags, when, verified or not, the items shipped.
    List {
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    /// One release: its tags, when, whether verified, each item it shipped with its title and stage, and the steps
    /// back. Takes a release id (REL-n), a tag, or a service key (its newest release).
    Show { target: String },
    /// Fold a duplicate release into the one that holds all its tags; its work joins that release.
    Merge {
        id: String,
        #[arg(long)]
        into: String,
    },
    /// CER-587: take an item off a release that claimed it but does not carry it (`--reason` required): its stage is
    /// derived again without the release.
    Unlink {
        id: String,
        work: String,
        #[arg(long)]
        reason: String,
    },
    /// Per service: the tag in prod and the PRs merged into release, patch-release and main since. No GitHub
    /// call: it reads the last `sync gh` and the recorded releases.
    Status,
    /// Record an install of a repo with no QA environment (loom itself: `make -C loom install` runs it): every
    /// merged PR whose merge commit the installed revision contains is in prod, so its items are done.
    Installed {
        /// The `[gh.repos]` key or repo name; default the repo the checkout is a clone of (its directory under
        /// `[gh] clones`, else its `origin` remote).
        #[arg(long)]
        repo: Option<String>,
        /// The revision installed.
        #[arg(long, default_value = "HEAD")]
        rev: String,
        /// The checkout it was built from (default: the repo's clone under `[gh] clones`).
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// The steps that roll a service back to the tag its last release replaced (or every service of a release):
    /// from `[rollback]`, stored when the release was recorded. loom never runs them.
    Rollback {
        /// A `[gh.repos]` key or repo name, or a release id (REL-n).
        target: String,
    },
    /// Record the post-release checks (markdown) against a release.
    Verify {
        id: String,
        #[arg(short = 'f', long)]
        file: PathBuf,
    },
}

pub fn run(app: &mut App, cmd: ReleaseCmd) -> Result<Out> {
    match cmd {
        ReleaseCmd::Record { tags } => {
            let mut shipped = Vec::new();
            let mut ranges = Vec::new();
            let recorded = app.read(|r, _| r.releases())?;
            for arg in &tags {
                let t = release::parse_tag_arg(&app.cfg.gh, arg)?;
                if shipped.iter().any(|s: &Shipped| s.key == t.key) {
                    return Err(Error::usage(format!("{} is tagged twice", t.key)));
                }
                let released: Vec<&str> =
                    recorded.iter().filter_map(|r| r.tags.get(&t.key)).map(String::as_str).collect();
                let (prev, range) = release::read_range(&app.cfg.gh.clone_dir(&t.repo)?, &t, &released)?;
                shipped.push(Shipped {
                    key: t.key,
                    repo: t.repo,
                    tag: t.tag,
                    prev,
                    commits: range.commits,
                    prs: range.prs.clone(),
                    work_ids: Vec::new(),
                });
                ranges.push(range);
            }
            let rec = app.write(Source::Cli, |tx, ctx| release::record(tx, ctx, shipped, &ranges))?;
            let mut text = format!(
                "{} {}: {}",
                rec.release.id,
                match (rec.existing, rec.added.is_empty()) {
                    (false, _) => "recorded".to_string(),
                    (true, true) => "was already recorded".to_string(),
                    (true, false) => format!("was already recorded; added {}", rec.added.join(", ")),
                },
                if rec.release.work_ids.is_empty() {
                    "no linked work".to_string()
                } else {
                    rec.release.work_ids.join(", ")
                }
            );
            for s in &rec.shipped {
                let back = match rec.release.rollback.get(&s.key) {
                    Some(r) => format!("rollback {} step{}", r.steps.len(), if r.steps.len() == 1 { "" } else { "s" }),
                    None => format!("no rollback steps: add [rollback] {} to loom.toml", s.key),
                };
                text.push_str(&format!(
                    "\n  {} {}..{}: {} commits, {} PRs; {back}",
                    s.key,
                    s.prev,
                    s.tag,
                    s.commits,
                    s.prs.len()
                ));
            }
            for a in &rec.amended {
                let added = if a.added.is_empty() {
                    "nothing missed".to_string()
                } else {
                    format!("added {}", a.added.join(", "))
                };
                text.push_str(&format!(
                    "\n  {} already held {}: re-recorded there, {added}",
                    a.release,
                    a.tags.join(", ")
                ));
            }
            if !rec.release.rollback.is_empty() {
                text.push_str(&format!("\n`loom release rollback {}` prints the steps.", rec.release.id));
            }
            if let Some(more) = holders_text(&rec) {
                text.push_str(&format!("\n{more}"));
            }
            Out::new(&rec, text)
        }
        ReleaseCmd::List { limit } => {
            let mut all = app.read(|r, _| r.releases())?;
            all.sort_by_key(|r| std::cmp::Reverse(r.recorded_at));
            all.truncate(limit);
            let text: Vec<String> = all
                .iter()
                .map(|r| {
                    let tags: Vec<String> = r.tags.iter().map(|(k, t)| format!("{k}={t}")).collect();
                    let verified = if r.verified_at.is_some() { "verified" } else { "NOT VERIFIED" };
                    format!("{} {} {} {verified}: {}", r.id, r.recorded_at, tags.join(" "), r.work_ids.join(", "))
                })
                .collect();
            let text = if text.is_empty() { "No release recorded.".to_string() } else { text.join("\n") };
            Out::new(&all, text)
        }
        ReleaseCmd::Show { target } => {
            let all = app.read(|r, _| r.releases())?;
            let mut live: Vec<&crate::domain::model::Release> = all.iter().filter(|r| r.merged_into.is_none()).collect();
            live.sort_by_key(|r| std::cmp::Reverse(r.recorded_at));
            let key = app.cfg.gh.resolve(&target).map(|(k, _)| k);
            let rel = live
                .iter()
                .find(|r| r.id.eq_ignore_ascii_case(&target))
                .or_else(|| live.iter().find(|r| r.tags.values().any(|t| t == &target)))
                .or_else(|| live.iter().find(|r| key.as_ref().is_some_and(|k| r.tags.contains_key(k))))
                .copied()
                .ok_or_else(|| {
                    Error::usage(format!(
                        "no release {target}: `loom release list` names them; give a REL-n, a tag or a service key"
                    ))
                })?;
            let items = app.read(|r, _| {
                rel.work_ids
                    .iter()
                    .map(|w| Ok((w.clone(), r.work(w)?.map(|w| (w.title, w.stage.to_string())))))
                    .collect::<Result<Vec<_>>>()
            })?;
            let tags: Vec<String> = rel.tags.iter().map(|(k, t)| format!("{k}={t}")).collect();
            let mut lines = vec![format!(
                "{} {} {} ({})",
                rel.id,
                rel.recorded_at,
                tags.join(" "),
                match rel.verified_at {
                    Some(t) => format!("verified {t}"),
                    None => format!("NOT VERIFIED: `loom release verify {} -f <filled templates/release.md>`", rel.id),
                }
            )];
            for (id, w) in &items {
                match w {
                    Some((title, stage)) => lines.push(format!("  {id} {stage}: {title}")),
                    None => lines.push(format!("  {id} (not on this board)")),
                }
            }
            for (k, rb) in &rel.rollback {
                lines.push(format!("  rollback {k} to {}: {}", rb.prev, rb.steps.join(" && ")));
            }
            let shown = serde_json::json!({"release": rel, "items": items.iter().map(|(id, w)| serde_json::json!({
                "id": id, "title": w.as_ref().map(|x| &x.0), "stage": w.as_ref().map(|x| &x.1)})).collect::<Vec<_>>()});
            Out::new(&shown, lines.join("\n"))
        }
        ReleaseCmd::Merge { id, into } => {
            let rel = app.write(Source::Cli, |tx, ctx| release::merge(tx, ctx, &id, &into))?;
            Out::new(&rel, format!("{id} merged into {}: {}", rel.id, rel.work_ids.join(", ")))
        }
        ReleaseCmd::Unlink { id, work, reason } => {
            let rel = app.write(Source::Cli, |tx, ctx| release::unlink(tx, ctx, &id, &work, &reason))?;
            Out::new(&rel, format!("{work} is off {}; it still claims: {}", rel.id, rel.work_ids.join(", ")))
        }
        ReleaseCmd::Status => {
            let gh = app.cfg.gh.clone();
            let rows = app.read(|r, _| release::status(r, &gh))?;
            let text = rows.iter().map(status_line).collect::<Vec<_>>().join("\n");
            Out::new(&rows, text)
        }
        ReleaseCmd::Installed { repo, rev, dir } => {
            let gh = &app.cfg.gh;
            let (key, name) = match (&repo, &dir) {
                (Some(r), _) => {
                    gh.resolve(r).ok_or_else(|| Error::usage(format!("{r} is not a [gh.repos] key or repo")))?
                }
                (None, Some(d)) => {
                    release::repo_of_checkout(gh, d).and_then(|key| gh.resolve(&key)).ok_or_else(|| {
                        Error::usage(format!(
                            "{} is not a clone of a [gh.repos] repo (its origin remote names none): pass --repo <key>",
                            d.display()
                        ))
                    })?
                }
                (None, None) => {
                    return Err(Error::usage("which repo was installed? `--dir <its checkout>` or `--repo <key>`"));
                }
            };
            let dir = match dir {
                Some(d) => d,
                None => gh.clone_dir(&name)?,
            };
            let full = gh.repo_full(&gh.repos[&key])?;
            release::check_origin(gh, &dir, &full)?;
            let sha = release::rev_parse(&dir, &rev)?;
            let candidates = app.read(|r, _| release::not_installed(r, &full))?;
            let contained: Vec<_> =
                candidates.into_iter().filter(|p| release::contains(&dir, &sha, p.merge_sha.as_deref())).collect();
            let rec = app.write(Source::Cli, |tx, ctx| release::installed(tx, ctx, &full, &sha, &contained))?;
            let text = if rec.work_ids.is_empty() {
                format!("{name}@{}: nothing new installed", &sha[..sha.len().min(10)])
            } else {
                format!("{name}@{}: installed {}", &sha[..sha.len().min(10)], rec.work_ids.join(", "))
            };
            Out::new(&rec, text)
        }
        ReleaseCmd::Rollback { target } => {
            let found = app.read(|r, ctx| release::rollback_for(r, ctx.cfg, &target))?;
            let text = rollback_text(&found);
            Out::new(&found, text)
        }
        ReleaseCmd::Verify { id, file } => {
            let body = std::fs::read_to_string(&file)
                .map_err(|e| Error::usage(format!("cannot read {}: {e}", file.display())))?;
            let rel = app.write(Source::Cli, |tx, ctx| release::verify(tx, ctx, &id, &body))?;
            Out::new(&rel, format!("{} verified", rel.id))
        }
    }
}

/// `app  rel-v0.3.16 (REL-2, not verified)  release: #640 #641  patch-release: #650`
fn status_line(s: &release::ServiceStatus) -> String {
    let prod = match (&s.tag, &s.release_id, &s.installed) {
        (Some(tag), Some(id), _) => match s.verified_at {
            Some(_) => format!("{tag} ({id}, verified)"),
            None => format!("{tag} ({id}, NOT VERIFIED: fill templates/release.md, `loom release verify {id} -f F`)"),
        },
        (_, _, Some(i)) => format!("installed {} at {}", &i.sha[..i.sha.len().min(10)], i.at),
        _ => "no release recorded".to_string(),
    };
    let merged: Vec<String> = s
        .merged_since
        .iter()
        .map(|(base, prs)| {
            let nums: Vec<String> = prs.iter().map(|p| format!("#{}", p.number)).collect();
            format!("{base}: {}", nums.join(" "))
        })
        .collect();
    let merged = if merged.is_empty() { "nothing merged since".to_string() } else { merged.join("  ") };
    format!("{:<12} {prod}  {merged}", s.key)
}

/// CER-506: tags given together that sit in more than one release (the sync recorded each service on its own): every
/// holding release, and the verify command for each.
fn holders_text(rec: &release::ReleaseRecorded) -> Option<String> {
    if rec.amended.is_empty() {
        return None;
    }
    let mine: Vec<String> = rec.release.tags.iter().map(|(k, t)| format!("{k}={t}")).collect();
    let mut held = vec![(rec.release.id.as_str(), mine.join(", "))];
    held.extend(rec.amended.iter().map(|a| (a.release.as_str(), a.tags.join(", "))));
    let mut out = vec![format!("These tags sit in {} releases; run the prod checks and verify each:", held.len())];
    out.extend(held.iter().map(|(id, tags)| format!("  {id} ({tags}): `loom release verify {id} -f release.md`")));
    Some(out.join("\n"))
}

fn rollback_text(found: &release::RollbackFound) -> String {
    let mut out = Vec::new();
    for (key, r) in &found.services {
        let tag = found.release.tags.get(key).map(String::as_str).unwrap_or("?");
        out.push(format!("{key}: {tag} back to {} ({}), {} steps:", r.prev, found.release.id, r.steps.len()));
        out.extend(r.steps.iter().enumerate().map(|(i, s)| format!("  {}. {s}", i + 1)));
    }
    for key in &found.missing {
        out.push(format!("{key}: no steps were recorded; add [rollback] {key} to loom.toml for the next release"));
    }
    out.push("loom only shows these: a person runs them, with the owner's go for prod.".to_string());
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::model::Release;

    #[test]
    fn tags_split_over_releases_name_each_release_and_its_verify() {
        let release = Release {
            id: "REL-8".into(),
            tags: [("cm".to_string(), "v2".to_string())].into(),
            recorded_at: "2026-11-25T10:00:00Z".parse().unwrap(),
            verified_at: None,
            work_ids: vec![],
            merged_into: None,
            rollback: Default::default(),
        };
        let amended = vec![release::Amended { release: "REL-7".into(), tags: vec!["app=v1".into()], added: vec![] }];
        let rec = release::ReleaseRecorded { release, existing: true, shipped: vec![], added: vec![], amended };
        let text = holders_text(&rec).unwrap();
        assert!(text.starts_with("These tags sit in 2 releases"), "{text}");
        assert!(text.contains("REL-8 (cm=v2): `loom release verify REL-8 -f release.md`"), "{text}");
        assert!(text.contains("REL-7 (app=v1): `loom release verify REL-7 -f release.md`"), "{text}");
        let one = release::ReleaseRecorded { amended: vec![], ..rec };
        assert_eq!(holders_text(&one), None);
    }
}
