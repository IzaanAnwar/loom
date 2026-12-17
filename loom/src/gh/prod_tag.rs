//! Discover production tags from successful deploy runs. A family no release recorded yet counts only for a tag
//! that matches `[coord] prod_tags`; the first tag of a key with no release at all ships its whole history.

use std::path::PathBuf;

use super::lineage::{TagAsk, TagRow};
use super::release::{self, Range, ReleaseRecorded, Shipped, TagArg};
use crate::config::{Config, DeployConfig};
use crate::domain::ops::Ctx;
use crate::error::{Error, Result};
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
    /// `[coord] prod_tags`: a tag of a family nothing recorded yet is a prod release only when it matches one.
    pub prod_tags: Vec<String>,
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

/// The keys with a deploy workflow and a local clone that have a recorded family or `[coord] prod_tags` to follow.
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
        let mut families: Vec<String> =
            released.iter().filter(|t| !qa_tag(&cfg.deploy, key, t)).filter_map(|t| release::recorded_family(t)).collect();
        families.sort();
        families.dedup();
        if families.is_empty() && cfg.coord.prod_tags.is_empty() {
            continue;
        }
        let full = cfg.gh.repo_full(entry)?;
        let prod_tags = cfg.coord.prod_tags.clone();
        out.push(Watch { key: key.clone(), repo: repo.to_string(), full, dir, released, families, prod_tags });
    }
    Ok(out)
}

/// The recorded families and the literal prefix of each `[coord] prod_tags` glob, so a new prod family's newest tags
/// are read by name, not crowded out of an unfiltered window by other tags.
pub fn asks(watches: &[Watch]) -> Vec<TagAsk> {
    let mut out: Vec<TagAsk> = Vec::new();
    for w in watches {
        let globs = w.prod_tags.iter().map(|g| literal(g));
        for family in w.families.iter().cloned().chain(globs) {
            let ask = TagAsk { repo: w.full.clone(), family, after: None };
            if !out.contains(&ask) {
                out.push(ask);
            }
        }
    }
    out
}

/// The prefix a `[coord] prod_tags` glob gives: the part before its first `*`, `?` or `[`, without the digits and
/// dots at its end, which belong to the version (`release-2026*` is `release-`, `rel-v1.*` is `rel-v`, `v1*` is ``).
/// The glob itself still decides which tags of a family nothing recorded count.
fn literal(glob: &str) -> String {
    let head = glob.split(['*', '?', '[']).next().unwrap_or_default();
    head.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.').to_string()
}

fn prod_tag(w: &Watch, tag: &str) -> bool {
    w.prod_tags.iter().any(|g| super::gate::glob_match(g, tag))
}

/// The prefixes a prod tag of `w` may have: its recorded families and its globs' literal prefixes.
fn prefixes(w: &Watch) -> Vec<String> {
    w.families.iter().cloned().chain(w.prod_tags.iter().map(|g| literal(g))).collect()
}

/// Where a tag name stands for `w`, before its runs are looked at.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Seen {
    /// Newer than its family's newest recorded tag, or of a family nothing recorded that `[coord] prod_tags` admits.
    New,
    /// Of a recorded family and no newer than its newest recorded tag.
    Old,
    /// A QA tag, no prod release's shape, or a family nothing recorded and `[coord] prod_tags` does not admit.
    Other,
}

fn seen(w: &Watch, tag: &str, deploy: &DeployConfig) -> (Seen, Vec<u64>) {
    // Only a known prefix followed by a numeric version is a prod release (`release::prod_version`): a pre-release,
    // a build or any other suffix is none, so it never starts a family or claims a history.
    if qa_tag(deploy, &w.key, tag) {
        return (Seen::Other, Vec::new());
    }
    let prefixes = prefixes(w);
    let Some((family, v)) = release::prod_version(tag, &prefixes) else { return (Seen::Other, Vec::new()) };
    let newest = w
        .released
        .iter()
        .filter_map(|t| release::prod_version(t, &prefixes))
        .filter(|(f, _)| *f == family)
        .map(|(_, v)| v)
        .max();
    let seen = match newest {
        Some(n) if v > n => Seen::New,
        Some(_) => Seen::Old,
        None if prod_tag(w, tag) => Seen::New,
        None => Seen::Other,
    };
    (seen, v)
}

/// The tags to record for `w`, oldest first: newer than its family's newest recorded tag, or of a family nothing
/// recorded and matching `[coord] prod_tags`; no QA tag or pre-release; and a deploy workflow of the key passed on
/// the tag itself.
pub fn deployed(w: &Watch, tags: &[TagRow], deploy: &DeployConfig) -> Vec<String> {
    let mut found: Vec<(Vec<u64>, String)> = tags
        .iter()
        .filter(|t| t.repo == w.full)
        .filter_map(|t| {
            let (seen, v) = seen(w, &t.name, deploy);
            let passed = t.runs.iter().any(|d| {
                d.passed()
                    && d.branch.as_deref() == Some(t.name.as_str())
                    && deploy.is_qa_deploy(Some(&w.key), &d.workflow)
            });
            (seen == Seen::New && passed).then(|| (v, t.name.clone()))
        })
        .collect();
    found.sort();
    found.dedup();
    found.into_iter().map(|(_, t)| t).collect()
}

/// One page of a prod tag ask (`names`, newest first) for the watches of `repo`: how many could be new prod
/// releases, and whether the page reached a recorded release's tag or an older one, past which nothing is new.
pub fn page_seen(watches: &[Watch], repo: &str, names: &[String], deploy: &DeployConfig) -> (usize, bool) {
    let mut new = 0;
    let mut old = false;
    for name in names {
        let seen: Vec<Seen> = watches.iter().filter(|w| w.full == repo).map(|w| seen(w, name, deploy).0).collect();
        if seen.contains(&Seen::New) {
            new += 1;
        } else if seen.contains(&Seen::Old) {
            old = true;
        }
    }
    (new, old)
}

/// Reads each tag's range from the clone, oldest first: a later tag's range starts at the one before it. A key that
/// has no release at all takes its first tag's whole history (an older tag in the clone may never have deployed).
pub fn ranges(w: &Watch, tags: &[String]) -> Vec<(String, std::result::Result<Detected, String>)> {
    let mut released = w.released.clone();
    let mut out = Vec::new();
    for tag in tags {
        let arg = TagArg { key: w.key.clone(), repo: w.repo.clone(), prev: None, tag: tag.clone() };
        let refs: Vec<&str> = released.iter().map(String::as_str).collect();
        let read = release::read_tag_range(&w.dir, &arg, &refs, released.is_empty()).map_err(|e| e.message).map(|(prev, range)| Detected {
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

/// Records a detected tag, unless a release already holds it (someone ran `release record` meanwhile). A
/// whole-history range was read while the key had no release; a release recorded for the key since then makes it
/// stale, so it is refused and the next sync reads the range again.
pub fn record(tx: &mut dyn Tx, ctx: &Ctx, d: Detected) -> Result<Option<ReleaseRecorded>> {
    let releases = tx.releases()?;
    if releases.iter().any(|r| r.tags.get(&d.shipped.key) == Some(&d.shipped.tag)) {
        return Ok(None);
    }
    if d.shipped.prev.is_empty()
        && let Some(r) = releases.iter().find(|r| r.tags.contains_key(&d.shipped.key))
    {
        return Err(Error::refused(format!(
            "{id} was recorded for {key} after this sync read {tag}'s whole history as its first release; not \
             recorded, the next sync reads its range again",
            id = r.id,
            key = d.shipped.key,
            tag = d.shipped.tag
        )));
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
            prod_tags: vec![],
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

    /// A family nothing recorded (an rc line, a new preprod line) is a prod release only when its
    /// tag matches `[coord] prod_tags`, and those globs are what the sync asks for.
    #[test]
    fn only_successful_prod_tag_runs_count_and_a_new_family_needs_prod_tags() {
        let tags = vec![
            tag("pre.v0.8.47", vec![run("pre.v0.8.47", "Terraform Deploy", "success")]),
            tag("core.v0.8.47", vec![run("core.v0.8.47", "Lint", "success")]),
            tag("core.v0.8.48", vec![run("main", "Terraform Deploy", "success")]),
            tag("edge.v0.1.2", vec![run("edge.v0.1.2", "Terraform Deploy", "success")]),
            tag("core.v0.8.49-rc1", vec![run("core.v0.8.49-rc1", "Terraform Deploy", "success")]),
        ];
        assert!(deployed(&watch(), &tags, &deploy()).is_empty(), "no prod_tags: no new family counts");
        let mut first = watch();
        first.released.clear();
        first.families.clear();
        first.prod_tags = vec!["edge.v*".into(), "rel-v*".into()];
        assert_eq!(deployed(&first, &tags, &deploy()), ["edge.v0.1.2"], "the rc and preprod lines never count");
        let asked: Vec<String> = asks(&[first]).into_iter().map(|a| a.family).collect();
        assert_eq!(asked, ["edge.v", "rel-v"]);
        let mut w = watch();
        w.families.push("pre.v".into());
        w.released.push("pre.v0.8.40".into());
        let qa = vec![tag("pre.v0.8.47", vec![run("pre.v0.8.47", "Terraform Deploy", "success")])];
        assert!(deployed(&w, &qa, &deploy()).is_empty(), "a QA tag is never a prod release");
    }

    /// An rc of the same prefix parses as family `rel-v1.0.0-rc`, which `rel-v*`
    /// matches; it is dropped before a family is chosen, so only the stable tag counts.
    #[test]
    fn a_same_prefix_rc_is_no_prod_release() {
        let mut w = watch();
        w.released.clear();
        w.families.clear();
        w.prod_tags = vec!["rel-v*".into()];
        let tags = vec![
            tag("rel-v1.0.0", vec![run("rel-v1.0.0", "Terraform Deploy", "success")]),
            tag("rel-v1.0.0-rc1", vec![run("rel-v1.0.0-rc1", "Terraform Deploy", "success")]),
            tag("rel-v1.0.1+build5", vec![run("rel-v1.0.1+build5", "Terraform Deploy", "success")]),
            tag("rel-v2-rc.1.2", vec![run("rel-v2-rc.1.2", "Terraform Deploy", "success")]),
            tag("rel-v1.2.3-rc1+build5", vec![run("rel-v1.2.3-rc1+build5", "Terraform Deploy", "success")]),
            tag("rel-v1.0.0/rc1", vec![run("rel-v1.0.0/rc1", "Terraform Deploy", "success")]),
        ];
        assert_eq!(deployed(&w, &tags, &deploy()), ["rel-v1.0.0"]);
        w.released.push("rel-v1.0.0-rc1".into());
        assert_eq!(deployed(&w, &tags, &deploy()), ["rel-v1.0.0"], "a recorded rc is no family either");
        let mut r = watch();
        r.released.clear();
        r.families.clear();
        r.prod_tags = vec!["release-*".into()];
        let ok = |t: &str| tag(t, vec![run(t, "Terraform Deploy", "success")]);
        let tags = ["release-1.0.0", "release-1.0.0-rc.v2", "release-2026.12.01-hotfix.v2", "release-1-rc-v2"].map(ok);
        assert_eq!(deployed(&r, &tags, &deploy()), ["release-1.0.0"]);
        // A recorded dotted rc starts no family: its next rc is no release.
        let mut rc = watch();
        rc.prod_tags.clear();
        rc.released = vec!["rel-v0.9.0".into(), "rel-v1.0.0-rc.1".into()];
        rc.families = rc.released.iter().filter_map(|t| release::recorded_family(t)).collect();
        assert_eq!(rc.families, ["rel-v"]);
        assert!(deployed(&rc, &[ok("rel-v1.0.0-rc.2")], &deploy()).is_empty());
        // A glob's literal that ends inside a version names the family before it.
        let mut pinned = watch();
        pinned.released.clear();
        pinned.families.clear();
        pinned.prod_tags = vec!["release-2026*".into(), "v1*".into(), "rel-v1.*".into()];
        let tags = ["release-2026.12.01", "v1.2.3", "v12.0", "rel-v1.4.0", "rel-v10.0"].map(ok);
        assert_eq!(deployed(&pinned, &tags, &deploy()), ["v1.2.3", "rel-v1.4.0", "v12.0", "release-2026.12.01"]);
    }

    /// Seeded: random recorded tags (stable and pre-release, families taken as `watches` takes them), random globs and
    /// random pre-release candidates. No candidate with anything after its version is ever a new prod release.
    #[test]
    fn no_pre_release_is_ever_new_whatever_was_recorded() {
        let mut seed: u64 = 0x0dd_ba11_cafe_f00d;
        let mut next = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let stems = ["rel-v", "release-", "app-", "obs.v", "v", "app-2-v", "core.v"];
        let suffixes = ["-rc.1", "-rc.2", "-rc1", "+build.5", ".dev2", "-beta.1", "-1", "-hotfix.v2", "/rc1", "@x", "rc1"];
        let globs = ["rel-v*", "release-*", "release-2026*", "v1*", "app-*", "rel-v1.*", "obs.v0*"];
        let version = |next: &mut dyn FnMut(u64) -> u64| {
            let parts = 1 + next(3);
            (0..parts).map(|_| next(30).to_string()).collect::<Vec<_>>().join(".")
        };
        for _ in 0..3_000 {
            let mut w = watch();
            w.released = (0..1 + next(4))
                .map(|_| {
                    let stem = stems[next(stems.len() as u64) as usize];
                    let v = version(&mut next);
                    match next(2) {
                        0 => format!("{stem}{v}"),
                        _ => format!("{stem}{v}{}", suffixes[next(suffixes.len() as u64) as usize]),
                    }
                })
                .collect();
            w.families = w.released.iter().filter_map(|t| release::recorded_family(t)).collect();
            w.prod_tags = (0..next(3)).map(|_| globs[next(globs.len() as u64) as usize].to_string()).collect();
            let stem = stems[next(stems.len() as u64) as usize];
            let fresh = format!("{stem}{}{}", version(&mut next), suffixes[next(suffixes.len() as u64) as usize]);
            // Half the time the next one of a recorded pre-release (`…-rc.1` then `…-rc.2`).
            let recorded_pre = w.released.iter().find(|t| suffixes.iter().any(|x| t.ends_with(x)));
            let candidate = match recorded_pre.filter(|_| next(2) == 0) {
                Some(t) => {
                    let head = t.trim_end_matches(|c: char| c.is_ascii_digit());
                    match t[head.len()..].parse::<u64>() {
                        Ok(n) => format!("{head}{}", n + 1),
                        Err(_) => fresh,
                    }
                }
                None => fresh,
            };
            assert_ne!(seen(&w, &candidate, &deploy()).0, Seen::New, "{candidate} after {:?} with {:?}", w.released, w.prod_tags);
        }
    }

    /// A page of QA tags, rcs and tags no prod glob admits holds nothing new, so the
    /// sync reads the next page; a page that reaches a recorded tag stops it.
    #[test]
    fn a_page_of_rejected_tags_asks_for_the_next() {
        let mut fresh = watch();
        fresh.released.clear();
        fresh.families.clear();
        fresh.prod_tags = vec!["core.v*".into()];
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let qa = names(&["pre.v0.8.50", "core.v0.8.50-rc2", "core.v0.8.50-rc1", "pre.v0.8.49", "edge.v0.1.0"]);
        assert_eq!(page_seen(&[fresh.clone()], "acme/acme-infra", &qa, &deploy()), (0, false));
        let next = names(&["core.v0.8.49", "pre.v0.8.48"]);
        assert_eq!(page_seen(&[fresh], "acme/acme-infra", &next, &deploy()), (1, false));
        let reached = names(&["pre.v0.8.46", "core.v0.8.45", "core.v0.8.44"]);
        assert_eq!(page_seen(&[watch()], "acme/acme-infra", &reached, &deploy()), (1, true));
        assert_eq!(page_seen(&[watch()], "acme/other", &reached, &deploy()), (0, false), "another repo's watch");
    }
}
