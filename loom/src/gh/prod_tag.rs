//! Discover production tags from successful deploy runs, including a service's first recorded tag.

use std::path::PathBuf;

use super::lineage::{TagAsk, TagRow};
use super::release::{self, Range, ReleaseRecorded, Shipped, TagArg};
use crate::config::{Config, DeployConfig};
use crate::domain::ops::Ctx;
use crate::error::Result;
use crate::store::{Reader, Tx};

/// One `[gh.repos]` key whose prod tags the sync follows.
#[derive(Clone, Debug, PartialEq)]
pub struct Watch {
    pub key: String,
    /// The repo name, as `[gh.repos]` maps it.
    pub repo: String,
    /// owner/name.
    pub full: String,
    pub dir: PathBuf,
    /// Every tag a release recorded for the key: where each new range starts.
    pub released: Vec<String>,
    /// The tag prefixes (`rel-v`, `obs.v`) of those tags, QA tags left out.
    pub families: Vec<String>,
}

/// A detected prod tag and the range it ships, read from the clone.
#[derive(Clone, Debug, PartialEq)]
pub struct Detected {
    pub shipped: Shipped,
    pub range: Range,
}

fn qa_tag(deploy: &DeployConfig, key: &str, tag: &str) -> bool {
    deploy.qa_tags.get(key).is_some_and(|globs| globs.iter().any(|g| super::gate::glob_match(g, tag)))
}

/// The keys with a deploy workflow, and a local clone.
pub fn watches(r: &dyn Reader, cfg: &Config) -> Result<Vec<Watch>> {
    let releases = r.releases()?;
    let mut out = Vec::new();
    for (key, entry) in &cfg.gh.repos {
        let repo = super::GhConfig::repo_name(entry);
        if !cfg.deploy.deploys(Some(key)) {
            continue;
        }
        let Some(dir) = cfg.gh.clone_dir(repo).ok().filter(|d| d.join(".git").exists()) else { continue };
        let released: Vec<String> = releases.iter().filter_map(|x| x.tags.get(key).cloned()).collect();
        let mut families: Vec<String> = released
            .iter()
            .filter(|t| !qa_tag(&cfg.deploy, key, t))
            .filter_map(|t| release::version(t).map(|(p, _)| p.to_string()))
            .collect();
        families.sort();
        families.dedup();
        let full = cfg.gh.repo_full(entry)?;
        out.push(Watch { key: key.clone(), repo: repo.to_string(), full, dir, released, families });
    }
    Ok(out)
}

pub fn asks(watches: &[Watch]) -> Vec<TagAsk> {
    watches.iter().flat_map(|w| {
        w.families.iter().cloned().chain(std::iter::once(String::new()))
            .map(|family| TagAsk { repo: w.full.clone(), family })
    }).collect()
}

/// The tags to record for `w`, oldest first: newer than its family's newest recorded tag (if any), no QA tag,
/// and a deploy workflow of the key passed on the tag itself.
pub fn deployed(w: &Watch, tags: &[TagRow], deploy: &DeployConfig) -> Vec<String> {
    let newest = |family: &str| {
        w.released.iter().filter_map(|t| release::version(t)).filter(|(p, _)| *p == family).map(|(_, v)| v).max()
    };
    let mut found: Vec<(Vec<u64>, String)> = tags
        .iter()
        .filter(|t| t.repo == w.full && !qa_tag(deploy, &w.key, &t.name))
        .filter_map(|t| {
            let (family, v) = release::version(&t.name)?;
            let newer = newest(family).is_none_or(|n| v > n);
            let passed = t.runs.iter().any(|d| {
                d.passed()
                    && d.branch.as_deref() == Some(t.name.as_str())
                    && deploy.is_qa_deploy(Some(&w.key), &d.workflow)
            });
            (newer && passed).then(|| (v, t.name.clone()))
        })
        .collect();
    found.sort();
    found.dedup();
    found.into_iter().map(|(_, t)| t).collect()
}

/// Reads each tag's range from the clone, oldest first: a later tag's range starts at the one before it.
pub fn ranges(w: &Watch, tags: &[String]) -> Vec<(String, std::result::Result<Detected, String>)> {
    let mut released = w.released.clone();
    let mut out = Vec::new();
    for tag in tags {
        let arg = TagArg { key: w.key.clone(), repo: w.repo.clone(), prev: None, tag: tag.clone() };
        let refs: Vec<&str> = released.iter().map(String::as_str).collect();
        let read = release::read_tag_range(&w.dir, &arg, &refs, true).map_err(|e| e.message).map(|(prev, range)| Detected {
            shipped: Shipped {
                key: w.key.clone(),
                repo: w.repo.clone(),
                tag: tag.clone(),
                prev,
                commits: range.commits,
                prs: range.prs.clone(),
                work_ids: Vec::new(),
            },
            range,
        });
        if read.is_ok() {
            released.push(tag.clone());
        }
        out.push((format!("{}={tag}", w.key), read));
    }
    out
}

/// Records a detected tag, unless a release already holds it (someone ran `release record` meanwhile).
pub fn record(tx: &mut dyn Tx, ctx: &Ctx, d: Detected) -> Result<Option<ReleaseRecorded>> {
    let held = tx.releases()?.iter().any(|r| r.tags.get(&d.shipped.key) == Some(&d.shipped.tag));
    if held {
        return Ok(None);
    }
    release::record(tx, ctx, vec![d.shipped], &[d.range]).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::Ts;
    use crate::domain::model::Deploy;

    fn run(tag: &str, workflow: &str, conclusion: &str) -> Deploy {
        let at: Ts = "2026-11-25T10:00:00Z".parse().unwrap();
        Deploy {
            id: format!("{tag}-{workflow}"),
            repo: "acme/acme-infra".into(),
            sha: "abc1234".into(),
            workflow: workflow.into(),
            event: Some("push".into()),
            branch: Some(tag.into()),
            status: "completed".into(),
            conclusion: Some(conclusion.into()),
            url: None,
            created_at: Some(at),
            updated_at: Some(at),
            synced_at: at,
        }
    }

    fn tag(name: &str, runs: Vec<Deploy>) -> TagRow {
        TagRow { repo: "acme/acme-infra".into(), name: name.into(), sha: "abc1234".into(), runs }
    }

    fn watch() -> Watch {
        Watch {
            key: "infra".into(),
            repo: "acme-infra".into(),
            full: "acme/acme-infra".into(),
            dir: PathBuf::from("/nonexistent"),
            released: vec!["core.v0.8.44".into(), "obs.v0.9.66".into()],
            families: vec!["core.v".into(), "obs.v".into()],
        }
    }

    fn deploy() -> DeployConfig {
        let mut d = DeployConfig::default();
        d.repos.insert("infra".into(), vec!["Terraform Deploy".into()]);
        d.qa_tags.insert("infra".into(), vec!["pre.v*".into()]);
        d
    }

    #[test]
    fn a_newer_tag_of_a_recorded_family_whose_deploy_passed_is_detected() {
        let tags = vec![
            tag("core.v0.8.46", vec![run("core.v0.8.46", "Terraform Deploy", "success")]),
            tag("core.v0.8.45", vec![run("core.v0.8.45", "Terraform Deploy", "success")]),
            tag("obs.v0.9.67", vec![run("obs.v0.9.67", "Terraform Deploy", "failure")]),
            tag("core.v0.8.44", vec![run("core.v0.8.44", "Terraform Deploy", "success")]),
            tag("core.v0.8.43", vec![run("core.v0.8.43", "Terraform Deploy", "success")]),
        ];
        assert_eq!(deployed(&watch(), &tags, &deploy()), vec!["core.v0.8.45", "core.v0.8.46"], "oldest first");
    }

    #[test]
    fn only_successful_prod_tag_runs_count_including_a_new_family() {
        let tags = vec![
            tag("pre.v0.8.47", vec![run("pre.v0.8.47", "Terraform Deploy", "success")]),
            tag("core.v0.8.47", vec![run("core.v0.8.47", "Lint", "success")]),
            tag("core.v0.8.48", vec![run("main", "Terraform Deploy", "success")]),
            tag("edge.v0.1.2", vec![run("edge.v0.1.2", "Terraform Deploy", "success")]),
        ];
        assert_eq!(deployed(&watch(), &tags, &deploy()), ["edge.v0.1.2"]);
        let mut first = watch();
        first.released.clear();
        first.families.clear();
        assert_eq!(deployed(&first, &tags, &deploy()), ["edge.v0.1.2"]);
        assert_eq!(asks(&[first])[0].family, "");
        let mut w = watch();
        w.families.push("pre.v".into());
        w.released.push("pre.v0.8.40".into());
        let qa = vec![tag("pre.v0.8.47", vec![run("pre.v0.8.47", "Terraform Deploy", "success")])];
        assert!(deployed(&w, &qa, &deploy()).is_empty(), "a QA tag is never a prod release");
    }
}
