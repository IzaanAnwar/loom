//! `release record`: the shipped work is every work item linked from `git log <prev>..<tag>` in the local
//! clone. Git is only read (`git -C`); a missing tag is fetched, and no branch is ever touched.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{GhConfig, link};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::{Pr, PrState, Release, Rollback};
use crate::domain::ops::{self, Ctx};
use crate::error::{Error, Result};
use crate::store::{EventQuery, PrQuery, Reader, Tx};

/// One `--tag key=tag` (or `key=prev..tag`) resolved against a clone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shipped {
    pub key: String,
    pub repo: String,
    pub tag: String,
    pub prev: String,
    pub commits: u32,
    /// PR numbers named by merge or squash commit subjects.
    pub prs: Vec<i64>,
    pub work_ids: Vec<String>,
}

/// `release record --json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReleaseRecorded {
    pub release: Release,
    /// True when a release already holds these tags: nothing new was recorded, and work the range links that the
    /// release missed was added to it (`added`).
    pub existing: bool,
    pub shipped: Vec<Shipped>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<String>,
    /// Tags given beside new ones that an earlier release already held: re-recorded into that release.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub amended: Vec<Amended>,
}

/// A re-recorded tag's release and the work it added.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Amended {
    pub release: String,
    pub tags: Vec<String>,
    pub added: Vec<String>,
}

/// What a range of commits says about the work it carries, before the store is asked which items exist.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Range {
    pub commits: u32,
    pub prs: Vec<i64>,
    /// Every commit in the range: a merged PR whose merge commit is one of them is in it, whatever its subject says.
    pub shas: Vec<String>,
    pub branches: Vec<String>,
    pub text: String,
}

pub struct TagArg {
    pub key: String,
    pub repo: String,
    pub prev: Option<String>,
    pub tag: String,
}

pub fn parse_tag_arg(cfg: &GhConfig, arg: &str) -> Result<TagArg> {
    let (key, spec) = arg.split_once('=').ok_or_else(|| Error::usage(format!("--tag wants key=tag: {arg}")))?;
    let (key, repo) = cfg
        .resolve(key)
        .ok_or_else(|| Error::usage(format!("unknown repo {key:?}; use a key or name from loom.toml [gh.repos]")))?;
    let (prev, tag) = match spec.split_once("..") {
        Some((p, t)) => (Some(p.to_string()), t.to_string()),
        None => (None, spec.to_string()),
    };
    for t in prev.iter().chain(std::iter::once(&tag)) {
        if !is_tag_name(t) {
            return Err(Error::usage(format!("not a tag name: {t:?}")));
        }
    }
    Ok(TagArg { key, repo, prev, tag })
}

pub(super) fn is_tag_name(t: &str) -> bool {
    !t.is_empty()
        && !t.starts_with('-')
        && !t.contains("..")
        && t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | '+'))
}

pub(crate) fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = super::cmd::git(dir, args, super::cmd::GIT_DEADLINE)
        .map_err(|e| Error::internal(format!("cannot run git: {e}")))?;
    if !out.status.success() {
        return Err(Error::internal(format!(
            "git {} in {}: {}",
            args.join(" "),
            dir.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn ensure_tag(dir: &Path, tag: &str) -> Result<()> {
    let refname = format!("refs/tags/{tag}");
    if git(dir, &["rev-parse", "--verify", "--quiet", &refname]).is_ok() {
        return Ok(());
    }
    git(dir, &["fetch", "--quiet", "origin", &format!("{refname}:{refname}")])?;
    Ok(())
}

/// The version parts after the tag's prefix: `rel-v0.3.19` is (`rel-v`, [0, 3, 19]).
pub(crate) fn version(tag: &str) -> Option<(&str, Vec<u64>)> {
    let start = tag.char_indices().rev().take_while(|(_, c)| c.is_ascii_digit() || *c == '.').last()?.0;
    let start = start + tag[start..].find(|c: char| c.is_ascii_digit())?;
    let parts: Option<Vec<u64>> = tag[start..].split('.').map(|p| p.parse().ok()).collect();
    Some((&tag[..start], parts?))
}

/// A prod release's version: `N`, `N.N`, `N.N.N` or `N.N.N.N`, digits only.
fn numeric_version(s: &str) -> Option<Vec<u64>> {
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() > 4 || parts.iter().any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    parts.iter().map(|p| p.parse().ok()).collect()
}

/// A tag as a prod release of one of `prefixes` (each `[coord] prod_tags` glob's literal prefix, the part before its
/// `*`, and the families of recorded releases): the tag is the prefix followed by exactly `v?N(.N){0,3}`, and its
/// family is the prefix with that `v`. Anything else after the prefix (a suffix, a later `v`, `/`, `@`) is no prod
/// release: `rel-v1.0.0` is one of `rel-v`, `rel-v1.0.0-rc1`, `rel-v2-rc.1.2` and `rel-v1.0.0/rc1` are none. The
/// longest prefix wins.
pub(crate) fn prod_version(tag: &str, prefixes: &[String]) -> Option<(String, Vec<u64>)> {
    prefixes
        .iter()
        .filter_map(|p| {
            let rest = tag.strip_prefix(p.as_str())?;
            let (v, rest) = match rest.strip_prefix(['v', 'V']) {
                Some(r) => (&rest[..1], r),
                None => ("", rest),
            };
            numeric_version(rest).map(|n| (format!("{p}{v}"), n))
        })
        .max_by_key(|(family, _)| family.len())
}

/// The family of a recorded release's tag, for a key no `[coord] prod_tags` glob names: the tag is
/// `<prefix>v?N(.N){0,3}`, the prefix empty or ending in a character that is no letter or digit, and the family is
/// the prefix with its `v` (`rel-v0.3.19` is of `rel-v`, `obs.v0.9.66` of `obs.v`, `2026.12.01` of ``). A tag of no
/// such shape starts no family.
pub(crate) fn recorded_family(tag: &str) -> Option<String> {
    let family = (0..=tag.len()).filter(|&i| tag.is_char_boundary(i)).find_map(|i| {
        let prefix = &tag[..i];
        let free = prefix.is_empty() || prefix.ends_with(|c: char| !c.is_ascii_alphanumeric());
        free.then(|| prod_version(tag, &[prefix.to_string()]).map(|(family, _)| family)).flatten()
    })?;
    // A family holds no version of its own: `rel-v1.0.0-rc.1` would make `rel-v1.0.0-rc.` one, and its next rc a
    // release.
    let stem = family.strip_suffix(['v', 'V']);
    (!holds_version(stem.unwrap_or(&family), stem.is_none())).then_some(family)
}

/// Whether a family's stem `s` holds a version: a number that starts `s`, follows a character that is no letter or
/// digit, or follows such a `v`, and is `v`-marked (`v1`), dotted (`1.0.0`, `2026.12.01`), followed by a word
/// (`23-rc.`), or any such number when the family has no `v` of its own (`release-5-`, so `release-5-1` is no
/// release). `app-2-` (of `app-2-v`), `app2-` and `x86-` hold none.
fn holds_version(s: &str, bare: bool) -> bool {
    let b = s.as_bytes();
    let free = |j: usize| j == 0 || !b[j - 1].is_ascii_alphanumeric();
    (0..b.len()).filter(|&i| b[i].is_ascii_digit()).any(|i| {
        let marked = i > 0 && matches!(b[i - 1], b'v' | b'V') && free(i - 1);
        let len = b[i..].iter().take_while(|c| c.is_ascii_digit() || **c == b'.').count();
        let dotted = s[i..i + len].trim_end_matches('.').contains('.');
        let worded = s[i + len..].bytes().any(|c| c.is_ascii_alphabetic());
        marked || (free(i) && (dotted || worded || bare))
    })
}

#[cfg(test)]
mod prod_version_tests {
    use super::*;

    const GLOBS: [&str; 5] = ["rel-v*", "release-*", "app-*", "obs.v*", "x86-v*"];

    fn prefixes() -> Vec<String> {
        GLOBS.iter().map(|g| g.split('*').next().unwrap().to_string()).collect()
    }

    /// Every tag the reviews named, and the shapes around them: only a prefix followed by a numeric version is prod.
    #[test]
    fn only_a_prefix_and_a_numeric_version_is_a_prod_release() {
        let prod: [(&str, &str, &[u64]); 10] = [
            ("rel-v0.3.19", "rel-v", &[0, 3, 19]),
            ("rel-v1.0.0", "rel-v", &[1, 0, 0]),
            ("rel-v2", "rel-v", &[2]),
            ("rel-v1.2.3.4", "rel-v", &[1, 2, 3, 4]),
            ("release-2026.12.01", "release-", &[2026, 12, 1]),
            ("release-v3.1", "release-v", &[3, 1]),
            ("app-1.2.0", "app-", &[1, 2, 0]),
            ("obs.v0.9.66", "obs.v", &[0, 9, 66]),
            ("x86-v3", "x86-v", &[3]),
            ("app-0.0.1", "app-", &[0, 0, 1]),
        ];
        for (tag, family, v) in prod {
            assert_eq!(prod_version(tag, &prefixes()), Some((family.to_string(), v.to_vec())), "{tag}");
        }
        let not_prod = [
            "rel-v1.0.0-rc1",
            "rel-v2-rc.1.2",
            "rel-v1.2.3-rc1+build5",
            "rel-v1.0.1+build5",
            "rel-v1.0.0/rc1",
            "rel-v1.0.0@x",
            "rel-v1.0rc1",
            "rel-v1.0.0.dev2",
            "rel-v1.0.0-hotfix1",
            "rel-v1.2.3.4.5",
            "rel-v",
            "rel-v.1",
            "rel-v1..2",
            "rel-v1.",
            "release-1.0.0-rc.v2",
            "release-2026.12.01-hotfix.v2",
            "release-2026.12.01-1",
            "release-2026.12.01-1+b2",
            "release-1-rc-v2",
            "app-1.2.0-beta-v2",
            "app-2-v1.0.0",
            "app2-v1.0.0",
            "core.v0.8.49-rc.2",
            "obs.v0.9.66-1",
            "x86-v3a",
            "pre.v0.8.47",
            "v1.2.3",
            "2026.12.01",
            "rel-1.0.0",
            "release-",
        ];
        for tag in not_prod {
            assert_eq!(prod_version(tag, &prefixes()), None, "{tag}");
        }
        assert!(not_prod.len() + prod.len() >= 30);
    }

    /// A recorded release's family by the strict grammar, for keys no glob names.
    #[test]
    fn a_recorded_family_is_its_prefix_and_v() {
        for (tag, family) in [
            ("rel-v0.3.19", Some("rel-v")),
            ("obs.v0.9.66", Some("obs.v")),
            ("2026.12.01", Some("")),
            ("app2-v1.0.0", Some("app2-v")),
            ("app-2-v1.0.0", Some("app-2-v")),
            ("x86-v3", Some("x86-v")),
            ("rel-v1.0.0-rc1", None),
            ("rel-v1.0.0/rc1", None),
            ("hotfix", None),
            ("rel-v1.0.0-rc.1", None),
            ("core.v0.8.49-rc.2", None),
            ("v2-beta.1", None),
            ("release-2026.12.01-1", None),
            ("app-v1.0.0-beta.1", None),
            ("v1.2.0+build.5", None),
            ("release-23-rc.2", None),
            ("release-5-1", None),
        ] {
            assert_eq!(recorded_family(tag).as_deref(), family, "{tag}");
        }
    }

    /// No tag whose remainder after the prefix is anything but `v?` and dotted digits is ever prod: seeded random
    /// remainders built from digits, dots, letters and the separators tags carry.
    #[test]
    fn no_non_numeric_remainder_is_ever_prod() {
        let alphabet: Vec<char> = "0123456789..vVrcab-+_/@x".chars().collect();
        let mut seed: u64 = 0x5eed_1234_abcd_0001;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let strict = |rest: &str| {
            let r = rest.strip_prefix(['v', 'V']).unwrap_or(rest);
            let parts: Vec<&str> = r.split('.').collect();
            parts.len() <= 4 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        };
        for _ in 0..20_000 {
            let len = 1 + (next() % 12) as usize;
            let rest: String = (0..len).map(|_| alphabet[(next() % alphabet.len() as u64) as usize]).collect();
            for p in prefixes() {
                let tag = format!("{p}{rest}");
                let got = prod_version(&tag, &[p.clone()]);
                assert_eq!(got.is_some(), strict(&rest), "{tag}");
            }
        }
    }
}

/// The highest tag with the same prefix and a lower version, so `rel-v0.3.19` follows `rel-v0.3.18`
/// and pre-release tags (`v1.2.0-rc1`) never count. `read_range` asks it of the tags recorded as released
/// first: a tag that failed and never deployed is not where the next release starts.
pub fn prev_tag(tags: &[&str], tag: &str) -> Option<String> {
    let (prefix, v) = version(tag)?;
    tags.iter()
        .filter_map(|t| version(t).filter(|(p, tv)| *p == prefix && *tv < v).map(|(_, tv)| (tv, *t)))
        .max()
        .map(|(_, t)| t.to_string())
}

/// The range `prev..tag`: `prev` is the one given, else the newest lower tag recorded as released for this key
/// (`released`), else the highest lower tag in the clone.
pub fn read_range(dir: &Path, arg: &TagArg, released: &[&str]) -> Result<(String, Range)> {
    read_tag_range(dir, arg, released, false)
}

pub(super) fn read_tag_range(dir: &Path, arg: &TagArg, released: &[&str], allow_first: bool) -> Result<(String, Range)> {
    if !dir.join(".git").exists() {
        return Err(Error::usage(format!("no git clone at {}", dir.display())));
    }
    if !is_tag_name(&arg.tag) {
        return Err(Error::usage("invalid release tag"));
    }
    ensure_tag(dir, &arg.tag)?;
    let prev = match arg.prev.clone().or_else(|| prev_tag(released, &arg.tag)) {
        Some(p) => {
            ensure_tag(dir, &p)?;
            p
        }
        // A service's first release, recorded by the sync: an older tag in the clone may never have deployed, so the
        // range is the tag's whole history.
        None if allow_first => String::new(),
        None => {
            let list = git(dir, &["tag", "--list"])?;
            let tags: Vec<&str> = list.lines().collect();
            match prev_tag(&tags, &arg.tag) {
                Some(prev) => prev,
                None => {
                    return Err(Error::usage(format!(
                        "no earlier tag than {} in {}; pass {}=<prev>..{}",
                        arg.tag, arg.repo, arg.key, arg.tag
                    )));
                }
            }
        }
    };
    let tip = format!("refs/tags/{}", arg.tag);
    let rev = if prev.is_empty() { tip } else { format!("refs/tags/{prev}..{tip}") };
    let log = git(dir, &["log", "--format=%H%x1f%s%x1f%b%x1e", &rev])?;
    Ok((prev, parse_log(&log)))
}

/// `%H\x1f%s\x1f%b\x1e` records: merge subjects name the PR and branch, squash subjects end in `(#N)`.
pub fn parse_log(log: &str) -> Range {
    let mut r = Range::default();
    for rec in log.split('\x1e').map(str::trim).filter(|s| !s.is_empty()) {
        r.commits += 1;
        let (sha, rest) = rec.split_once('\x1f').unwrap_or((rec, ""));
        r.shas.push(sha.to_string());
        let (subject, body) = rest.split_once('\x1f').unwrap_or((rest, ""));
        if let Some(rest) = subject.strip_prefix("Merge pull request #") {
            let num: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if let Ok(n) = num.parse() {
                r.prs.push(n);
            }
            if let Some((_, from)) = rest.split_once(" from ") {
                let branch = from.split_once('/').map(|(_, b)| b).unwrap_or(from).trim();
                r.branches.push(branch.to_string());
            }
        } else if let Some(open) = subject.rfind("(#")
            && subject.ends_with(')')
            && let Ok(n) = subject[open + 2..subject.len() - 1].parse()
        {
            r.prs.push(n);
        }
        r.text.push_str(subject);
        r.text.push('\n');
        r.text.push_str(body);
        r.text.push('\n');
    }
    r.prs.sort_unstable();
    r.prs.dedup();
    r
}

/// The PRs the range carries, by URL: those its subjects name, and merged PRs whose merge commit is in it (a rebase
/// merge names none).
fn range_prs(r: &dyn Reader, web: &str, repo: &str, range: &Range) -> Result<Vec<String>> {
    let mut urls: BTreeSet<String> = range.prs.iter().map(|n| format!("{web}/{repo}/pull/{n}")).collect();
    if !range.shas.is_empty() {
        let shas: BTreeSet<&str> = range.shas.iter().map(String::as_str).collect();
        for p in r.prs(&PrQuery { states: vec![PrState::Merged], ..Default::default() })? {
            if p.repo.eq_ignore_ascii_case(repo) && p.merge_sha.as_deref().is_some_and(|m| shas.contains(m)) {
                urls.insert(p.url);
            }
        }
    }
    Ok(urls.into_iter().collect())
}

/// Work items the range links to that exist, in id order.
pub fn shipped_work(r: &dyn Reader, prefix: &str, prs: &[String], range: &Range) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    let mut rejected = BTreeSet::new();
    for url in prs {
        let Some(pr) = r.pr(url)? else { continue };
        let linked: Vec<_> = pr.work_id.into_iter().chain(pr.also_work).collect();
        let named = pr.detail.named.into_iter()
            .chain(link::work_from_title(pr.title.as_deref().unwrap_or_default(), prefix))
            .chain(pr.branch.as_deref().and_then(|branch| link::work_from_branch(branch, prefix)));
        // A release must respect the PR sync's link decision, even when the merge copied the same foreign id.
        rejected.extend(named.filter(|id| !linked.contains(id)));
        ids.extend(linked);
    }
    let inferred = range.branches.iter().filter_map(|branch| link::work_from_branch(branch, prefix))
        .chain(link::work_from_text(&range.text, prefix, link::SHIPPED_KEYWORDS));
    ids.extend(inferred.filter(|id| !rejected.contains(id)));
    let mut out = Vec::new();
    for id in ids {
        if !out.contains(&id) && r.work(&id)?.is_some() {
            out.push(id);
        }
    }
    out.sort_by_key(|id: &String| id.rsplit('-').next().and_then(|n| n.parse::<u64>().ok()));
    Ok(out)
}

/// CER-587: takes an item off a release that claimed it but does not carry it (an observability tag that claimed an
/// infra item because its merges sat in the range). The release keeps its tags; the item's stage is derived again
/// without it, and the unlink stays in the history with its reason.
pub fn unlink(tx: &mut dyn Tx, ctx: &Ctx, release: &str, work: &str, reason: &str) -> Result<Release> {
    if reason.trim().is_empty() {
        return Err(Error::usage("say why the release does not carry it: --reason \"...\""));
    }
    let mut rel = tx.release(release)?.ok_or_else(|| Error::not_found("release", release))?;
    let w = ops::need_work(&*tx, work)?;
    if !rel.work_ids.contains(&w.id) {
        return Err(Error::refused(format!("{} does not claim {}: nothing to unlink", rel.id, w.id)));
    }
    rel.work_ids.retain(|x| x != &w.id);
    tx.update_release(&rel)?;
    let ev = ctx.event(ty::RELEASE_UNLINKED).subject(rel.id.clone()).work(Some(&w.id)).data(serde_json::json!({"reason": reason.trim()}));
    ops::emit(tx, ctx, ev)?;
    Ok(rel)
}

/// CER-587: the merged PRs of a range a tag line deploys: with `[deploy] tag_paths` naming path globs for the line
/// (`"<repo key>:<tag glob>"`), a PR whose changed files are known and match none of them is not in this release.
/// The paths a tag line deploys (`[deploy] tag_paths`); empty when no line names this tag.
fn line_globs<'a>(cfg: &'a crate::config::Config, key: &str, tag: &str) -> Vec<&'a String> {
    cfg.deploy
        .tag_paths
        .iter()
        .filter(|(line, _)| line.split_once(':').is_some_and(|(k, t)| k == key && super::gate::glob_match(t, tag)))
        .flat_map(|(_, g)| g)
        .collect()
}

pub fn deployed_by_line(r: &dyn Reader, cfg: &crate::config::Config, key: &str, tag: &str, urls: Vec<String>) -> Result<Vec<String>> {
    let globs = line_globs(cfg, key, tag);
    if globs.is_empty() {
        return Ok(urls);
    }
    let mut out = Vec::new();
    for url in urls {
        let keep = match r.pr(&url)? {
            Some(p) if !p.detail.files.is_empty() => {
                p.detail.files.iter().any(|f| globs.iter().any(|g| super::gate::glob_match(g, f)))
            }
            _ => true,
        };
        if keep {
            out.push(url);
        }
    }
    Ok(out)
}

/// A tag is recorded once. Tags that all sit in one release add the range's work that release missed (a re-record
/// with a corrected `prev..tag`); a tag already in a release, beside new ones, is re-recorded into that release and
/// the new tags make a release of their own (CER-308).
pub fn record(tx: &mut dyn Tx, ctx: &Ctx, shipped: Vec<Shipped>, ranges: &[Range]) -> Result<ReleaseRecorded> {
    let releases = tx.releases()?;
    let holder =
        |s: &Shipped| releases.iter().find(|r| r.tags.get(&s.key).is_some_and(|t| *t == s.tag)).map(|r| r.id.clone());
    let holders: Vec<Option<String>> = shipped.iter().map(holder).collect();
    if holders.iter().all(Option::is_none) || holders.iter().all(|h| h.is_some() && *h == holders[0]) {
        return record_one(tx, ctx, shipped, ranges);
    }
    let mut fresh = (Vec::new(), Vec::new());
    let mut held: BTreeMap<String, (Vec<Shipped>, Vec<Range>)> = BTreeMap::new();
    for ((s, range), h) in shipped.into_iter().zip(ranges.iter().cloned()).zip(holders) {
        let (ss, rs) = match h {
            Some(id) => held.entry(id).or_default(),
            None => &mut fresh,
        };
        ss.push(s);
        rs.push(range);
    }
    let mut amended = Vec::new();
    let mut last = None;
    for (id, (ss, rs)) in held {
        let tags = ss.iter().map(|s| format!("{}={}", s.key, s.tag)).collect();
        let rec = record_one(tx, ctx, ss, &rs)?;
        amended.push(Amended { release: id, tags, added: rec.added.clone() });
        last = Some(rec);
    }
    let mut rec = match last {
        Some(rec) if fresh.0.is_empty() => {
            amended.pop();
            rec
        }
        _ => record_one(tx, ctx, fresh.0, &fresh.1)?,
    };
    rec.amended = amended;
    Ok(rec)
}

fn record_one(tx: &mut dyn Tx, ctx: &Ctx, mut shipped: Vec<Shipped>, ranges: &[Range]) -> Result<ReleaseRecorded> {
    let mut prs: Vec<String> = Vec::new();
    for (s, range) in shipped.iter_mut().zip(ranges) {
        let repo = match ctx.cfg.gh.full_for_name(&s.repo) {
            Some(full) => full,
            None => ctx.cfg.gh.repo_full(&s.repo)?,
        };
        let urls = range_prs(tx, &ctx.cfg.gh.web(), &repo, range)?;
        let urls = deployed_by_line(&*tx, ctx.cfg, &s.key, &s.tag, urls)?;
        // Review PR #106 r1 A-S5: under a tag line's paths only its deployed PRs name items: a merge subject's
        // branch or a "fixes" line can't be checked against the paths, so it would bring back what was left out.
        let checked = Range::default();
        let range = if line_globs(ctx.cfg, &s.key, &s.tag).is_empty() { range } else { &checked };
        s.work_ids = shipped_work(tx, &ctx.cfg.work.prefix, &urls, range)?;
        prs.extend(urls);
    }
    prs.sort();
    prs.dedup();
    let tags: BTreeMap<String, String> = shipped.iter().map(|s| (s.key.clone(), s.tag.clone())).collect();
    let mut work_ids: Vec<String> = Vec::new();
    for id in shipped.iter().flat_map(|s| &s.work_ids) {
        if !work_ids.contains(id) {
            work_ids.push(id.clone());
        }
    }
    let releases = tx.releases()?;
    let holder = |key: &str, tag: &str| releases.iter().find(|r| r.tags.get(key).is_some_and(|t| t == tag));
    let held: Vec<(&String, &String, Option<&Release>)> = tags.iter().map(|(k, t)| (k, t, holder(k, t))).collect();
    if let Some((_, _, Some(first))) = held.first()
        && held.iter().all(|(_, _, r)| r.is_some_and(|r| r.id == first.id))
    {
        let mut release = (*first).clone();
        let unlinked = unlinked_from(&*tx, &release.id)?;
        let added: Vec<String> = work_ids.into_iter()
            .filter(|work| !release.work_ids.contains(work) && !unlinked.contains(work))
            .collect();
        if !added.is_empty() {
            release.work_ids.extend(added.iter().cloned());
            release.work_ids.sort();
            tx.update_release(&release)?;
            ops::emit(
                tx,
                ctx,
                ctx.event(ty::RELEASE_AMENDED)
                    .subject(release.id.as_str())
                    .data(json!({"work_ids": added, "prs": prs})),
            )?;
        }
        return Ok(ReleaseRecorded { release, existing: true, shipped, added, amended: Vec::new() });
    }
    if let Some((k, t, Some(r))) = held.iter().find(|(_, _, r)| r.is_some()) {
        return Err(Error::usage(format!(
            "{k} {t} is already recorded in {id}; record the other tags without it, or re-record {k}=<prev>..{t} \
             alone to add work {id} missed",
            id = r.id
        )));
    }
    let num = tx.max_release_num()? + 1;
    let rollback: BTreeMap<String, Rollback> = shipped
        .iter()
        .filter_map(|s| {
            if s.prev.is_empty() {
                return None;
            }
            let steps = ctx.cfg.rollback_steps(&s.key, &s.prev, &s.tag)?;
            Some((s.key.clone(), Rollback { prev: s.prev.clone(), steps }))
        })
        .collect();
    let release = Release {
        id: format!("REL-{num}"),
        tags: tags.clone(),
        recorded_at: ctx.now,
        verified_at: None,
        work_ids: work_ids.clone(),
        merged_into: None,
        rollback: rollback.clone(),
    };
    tx.insert_release(&release, num)?;
    let key: Vec<String> = tags.iter().map(|(k, v)| format!("{k}={v}")).collect();
    ops::emit(
        tx,
        ctx,
        ctx.event(ty::RELEASE_RECORDED)
            .subject(release.id.as_str())
            .data(json!({"tags": tags, "work_ids": work_ids, "rollback": rollback, "prs": prs}))
            .dedupe(format!("{}:{}", ty::RELEASE_RECORDED, key.join(","))),
    )?;
    Ok(ReleaseRecorded { release, existing: false, shipped, added: Vec::new(), amended: Vec::new() })
}

/// The items `release unlink` took off release `id`.
fn unlinked_from(r: &dyn Reader, id: &str) -> Result<BTreeSet<String>> {
    let query = EventQuery { kinds: vec![ty::RELEASE_UNLINKED.to_string()], subject: Some(id.to_string()), ..Default::default() };
    Ok(r.events(&query)?.into_iter().filter_map(|event| event.work_id).collect())
}

/// Set (to when) while a config change moves releases to renamed keys, until its file is written.
pub const KEYS_MOVING: &str = "release.keys_moving";
/// A config write is quick: a mark this old is one whose write stopped.
const MOVING_FOR: Duration = Duration::from_secs(60);

/// The rename under way: when it started and its exact moves. A mark of only a time (written before the moves were
/// kept) has none.
#[derive(Debug, Default, Deserialize, Serialize)]
struct Moving {
    at: Option<Ts>,
    moves: Vec<Moved>,
}

/// One key pair of a rename (`from` → `to`) and the releases it moved, so a stopped rename puts back exactly those:
/// two keys renamed into one each get their own releases back.
#[derive(Debug, Deserialize, Serialize)]
struct Moved {
    from: String,
    to: String,
    releases: Vec<String>,
}

fn moving(tx: &dyn Tx) -> Result<Option<Moving>> {
    Ok(tx.meta(KEYS_MOVING)?.map(|mark| {
        serde_json::from_str(&mark).unwrap_or_else(|_| Moving { at: mark.parse().ok(), moves: vec![] })
    }))
}

fn fresh(m: &Moving, now: Ts) -> bool {
    m.at.is_some_and(|at| now.secs_since(at) < MOVING_FOR.as_secs() as i64)
}

/// CER-784: renames one at a time. A rename still under way (a fresh mark) refuses another; one
/// that stopped is put back exactly first; then this one's moves are kept in the mark and its releases move. The
/// caller writes the config and clears the mark.
pub fn begin_renames(tx: &mut dyn Tx, ctx: &Ctx, moves: &[(String, String)]) -> Result<Vec<String>> {
    if let Some(m) = moving(&*tx)? {
        if fresh(&m, ctx.now) {
            return Err(Error::refused("another [gh.repos] key rename is under way: run this one again in a minute"));
        }
        put_back(tx, ctx, &m)?;
    }
    let mut mark = Moving { at: Some(ctx.now), moves: Vec::new() };
    for (from, to) in moves {
        let releases = rename_key(tx, ctx, from, to)?;
        mark.moves.push(Moved { from: from.clone(), to: to.clone(), releases });
    }
    tx.set_meta(KEYS_MOVING, &serde_json::to_string(&mark)?)?;
    Ok(mark.moves.into_iter().flat_map(|m| m.releases).collect())
}

/// CER-784: a key rename that stopped after the releases moved and before the config was written leaves
/// release keys the config doesn't name. Runs only while a stale mark says a rename stopped. The releases moved.
pub fn reconcile_keys(tx: &mut dyn Tx, ctx: &Ctx) -> Result<Vec<String>> {
    let Some(m) = moving(&*tx)? else { return Ok(vec![]) };
    if fresh(&m, ctx.now) {
        return Ok(vec![]);
    }
    let moved = put_back(tx, ctx, &m)?;
    tx.delete_meta(KEYS_MOVING)?;
    Ok(moved)
}

/// The stopped rename's own moves go back first, each release to the key it left (the config still names `from`,
/// not `to`); then each release key the config doesn't name goes back to the one configured key it maps to: the key
/// it was renamed from, else the configured repo it names.
fn put_back(tx: &mut dyn Tx, ctx: &Ctx, m: &Moving) -> Result<Vec<String>> {
    let gh = &ctx.cfg.gh;
    let mut moved = Vec::new();
    for back in m.moves.iter().rev() {
        if gh.repos.contains_key(&back.from) && !gh.repos.contains_key(&back.to) {
            moved.extend(move_key(tx, ctx, &back.to, &back.from, Some(&back.releases))?);
        }
    }
    let renames = tx.events(&EventQuery { kinds: vec![ty::RELEASE_KEY_RENAMED.into()], ..Default::default() })?;
    let missing: BTreeSet<String> =
        tx.releases()?.into_iter().flat_map(|r| r.tags.into_keys()).filter(|k| !gh.repos.contains_key(k)).collect();
    for key in missing {
        let mut to: BTreeSet<String> = renames
            .iter()
            .filter(|e| e.data["to"].as_str() == Some(key.as_str()))
            .filter_map(|e| e.data["from"].as_str().filter(|from| gh.repos.contains_key(*from)).map(str::to_string))
            .collect();
        if to.is_empty()
            && let Some((configured, _)) = gh.resolve(&key)
        {
            to.insert(configured);
        }
        if let [only] = to.into_iter().collect::<Vec<_>>().as_slice() {
            moved.extend(rename_key(tx, ctx, &key, only)?);
        }
    }
    Ok(moved)
}

/// CER-784: a `[gh.repos]` key renamed in the config takes its releases along: each release tagged under `from`
/// (and not already under `to`) carries the tag and its rollback under `to`. The ids of the releases moved.
pub fn rename_key(tx: &mut dyn Tx, ctx: &Ctx, from: &str, to: &str) -> Result<Vec<String>> {
    move_key(tx, ctx, from, to, None)
}

/// `rename_key` for the releases in `only` when given.
fn move_key(tx: &mut dyn Tx, ctx: &Ctx, from: &str, to: &str, only: Option<&[String]>) -> Result<Vec<String>> {
    let mut moved = Vec::new();
    for mut rel in tx.releases()? {
        if rel.tags.contains_key(to) || only.is_some_and(|ids| !ids.contains(&rel.id)) {
            continue;
        }
        let Some(tag) = rel.tags.remove(from) else { continue };
        rel.tags.insert(to.to_string(), tag);
        if let Some(steps) = rel.rollback.remove(from) {
            rel.rollback.insert(to.to_string(), steps);
        }
        tx.update_release(&rel)?;
        ops::emit(
            tx,
            ctx,
            ctx.event(ty::RELEASE_KEY_RENAMED)
                .subject(rel.id.as_str())
                .data(json!({"from": from, "to": to}))
                .dedupe(format!("{}:{}:{from}:{to}", ty::RELEASE_KEY_RENAMED, rel.id)),
        )?;
        moved.push(rel.id);
    }
    Ok(moved)
}

/// `release merge`: a release recorded twice over the same tags folds into the one that holds them all. Its work
/// joins that release, and listings, KPIs and `release status` no longer see it.
pub fn merge(tx: &mut dyn Tx, ctx: &Ctx, from: &str, into: &str) -> Result<Release> {
    let mut dup = tx.release(from)?.ok_or_else(|| Error::not_found("release", from))?;
    let mut keep = tx.release(into)?.ok_or_else(|| Error::not_found("release", into))?;
    if from == into || dup.merged_into.is_some() || keep.merged_into.is_some() {
        return Err(Error::usage(format!("{from} cannot merge into {into}: the same release, or one already merged")));
    }
    if let Some((k, t)) = dup.tags.iter().find(|(k, t)| keep.tags.get(*k) != Some(*t)) {
        return Err(Error::usage(format!(
            "{into} does not hold {k} {t}; a release merges only into one holding all its tags"
        )));
    }
    // An item unlinked from the survivor stays off it: the duplicate's claim does not bring it back.
    let unlinked = unlinked_from(&*tx, &keep.id)?;
    let moved: Vec<String> = dup.work_ids.iter().filter(|w| !unlinked.contains(*w)).cloned().collect();
    for w in &moved {
        if !keep.work_ids.contains(w) {
            keep.work_ids.push(w.clone());
        }
    }
    keep.work_ids.sort();
    tx.update_release(&keep)?;
    dup.merged_into = Some(keep.id.clone());
    tx.update_release(&dup)?;
    ops::emit(
        tx,
        ctx,
        ctx.event(ty::RELEASE_MERGED)
            .subject(from)
            .data(json!({"into": into, "work_ids": moved}))
            .dedupe(format!("{}:{from}", ty::RELEASE_MERGED)),
    )?;
    Ok(keep)
}

/// The releases whose prod checks passed: `verified`, and those whose every tag a verified release covers with the
/// same tag or a later one of its family. Those later checks ran against prod with the earlier code still running.
pub fn prod_checked(releases: &[(String, BTreeMap<String, String>)], verified: &BTreeSet<String>) -> BTreeSet<String> {
    let checked: Vec<(&String, &String)> =
        releases.iter().filter(|(id, _)| verified.contains(id)).flat_map(|(_, tags)| tags.iter()).collect();
    let covers = |later: &str, earlier: &str| match (version(later), version(earlier)) {
        (Some((lp, lv)), Some((ep, ev))) => lp == ep && lv >= ev,
        _ => later == earlier,
    };
    let mut out = verified.clone();
    for (id, tags) in releases {
        let all = tags.iter().all(|(k, t)| checked.iter().any(|(ck, ct)| *ck == k && covers(ct, t)));
        if !tags.is_empty() && all {
            out.insert(id.clone());
        }
    }
    out
}

/// The first verification stamps `verified_at` (the release row is this module's snapshot); a repeat is a no-op.
pub fn verify(tx: &mut dyn Tx, ctx: &Ctx, id: &str, body_md: &str) -> Result<Release> {
    let mut release = tx.release(id)?.ok_or_else(|| Error::not_found("release", id))?;
    let ev = ctx
        .event(ty::RELEASE_VERIFIED)
        .subject(id)
        .data(json!({ "body_md": body_md }))
        .dedupe(format!("{}:{id}", ty::RELEASE_VERIFIED));
    if ops::emit(tx, ctx, ev)?.is_some() {
        release.verified_at = Some(ctx.now);
        tx.update_release(&release)?;
    }
    Ok(release)
}

/// One release key's prod state: its newest recorded tag, the tag before, and what merged into each branch
/// of its repo that the tag does not carry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServiceStatus {
    pub key: String,
    pub repo: Option<String>,
    pub tag: Option<String>,
    pub release_id: Option<String>,
    /// When `release record` ran, which can be long after the tag was cut.
    pub recorded_at: Option<Ts>,
    pub verified_at: Option<Ts>,
    pub before: Option<String>,
    /// Base branch (`release`, `patch-release`, `main`) to its merged PRs the tag does not contain, newest first:
    /// by git ancestry in the local clone, else those merged after the release was recorded.
    /// `unknown` holds PRs synced before loom read base branches.
    pub merged_since: BTreeMap<String, Vec<Pr>>,
    /// A repo that ships by install (no prod tag): its latest recorded install; `merged_since` is then what that
    /// install did not carry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<InstallMark>,
    /// Every merged PR the tag does not contain, before `merged_since` is cut to the newest.
    #[serde(skip)]
    pub unshipped: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InstallMark {
    pub sha: String,
    pub at: Ts,
}

/// PRs listed per branch; the count of older ones is not needed to see what is waiting for prod.
const MERGED_SHOWN: usize = 30;

/// How far before its tag a release with no earlier tag looks for merges the tag lacks.
const FIRST_LOOKBACK: Duration = Duration::from_secs(60 * 24 * 3600);

/// The prod tag's commit in a local clone, and the time merges it could lack start from: the commit of the tag
/// before, else `FIRST_LOOKBACK` before this one.
struct TagInClone {
    dir: PathBuf,
    sha: String,
    from: Ts,
}

impl TagInClone {
    fn find(cfg: &GhConfig, name: &str, tag: &str, before: Option<&str>) -> Option<TagInClone> {
        let dir = cfg.clone_dir(name).ok().filter(|d| d.join(".git").exists())?;
        let sha = tag_commit(&dir, tag)?;
        let from = match before.and_then(|b| tag_commit(&dir, b)).and_then(|c| commit_time(&dir, &c)) {
            Some(t) => t,
            None => commit_time(&dir, &sha)?.minus(FIRST_LOOKBACK),
        };
        Some(TagInClone { dir, sha, from })
    }

    fn lacks(&self, p: &Pr, merge: &str) -> bool {
        p.merged_at.is_some_and(|m| m > self.from) && !contains(&self.dir, &self.sha, Some(merge))
    }
}

/// A tag missing from the clone is fetched once per process: status is read on every page load.
fn tag_commit(dir: &Path, tag: &str) -> Option<String> {
    static FETCHED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let rev = format!("refs/tags/{tag}^{{commit}}");
    let sha = || git(dir, &["rev-parse", "--verify", "--quiet", &rev]).ok().map(|s| s.trim().to_string());
    if let Some(s) = sha() {
        return Some(s);
    }
    if FETCHED.lock().is_ok_and(|mut f| f.insert(format!("{}\0{tag}", dir.display()))) {
        ensure_tag(dir, tag).ok()?;
        return sha();
    }
    None
}

fn commit_time(dir: &Path, sha: &str) -> Option<Ts> {
    let secs: i64 = git(dir, &["log", "-1", "--format=%ct", sha]).ok()?.trim().parse().ok()?;
    Some(Ts::from_unix_ms(secs * 1000))
}

/// `release status`: one row per `[gh.repos]` key and any key a release recorded, in key order.
pub fn status(r: &dyn Reader, cfg: &GhConfig) -> Result<Vec<ServiceStatus>> {
    let mut releases = r.releases()?;
    releases.sort_by_key(|r| std::cmp::Reverse(r.recorded_at));
    let merged = r.prs(&PrQuery { states: vec![PrState::Merged], ..Default::default() })?;
    let mut installs: BTreeMap<String, InstallMark> = BTreeMap::new();
    let mut installed_prs: BTreeSet<String> = BTreeSet::new();
    for e in r.events(&EventQuery { kinds: vec![ty::INSTALL_RECORDED.to_string()], ..Default::default() })? {
        let (Some(repo), Some(sha)) =
            (e.data.get("repo").and_then(|v| v.as_str()), e.data.get("sha").and_then(|v| v.as_str()))
        else {
            continue;
        };
        installs.insert(repo.to_string(), InstallMark { sha: sha.to_string(), at: e.ts });
        let prs = e.data.get("prs").and_then(|v| v.as_array()).into_iter().flatten();
        installed_prs.extend(prs.filter_map(|u| u.as_str().map(str::to_string)));
    }
    let mut keys: Vec<&String> = cfg.repos.keys().chain(releases.iter().flat_map(|r| r.tags.keys())).collect();
    keys.sort();
    keys.dedup();
    Ok(keys
        .into_iter()
        .map(|key| {
            let entry = cfg.repos.get(key);
            let repo = entry.map(|entry| GhConfig::repo_name(entry).to_string());
            let full = entry.and_then(|entry| cfg.repo_full(entry).ok());
            let tagged: Vec<_> = releases.iter().filter_map(|r| r.tags.get(key).map(|t| (r, t))).collect();
            // Versions compete within a tag family. Independent families have no common version sequence.
            let latest = tagged.iter().copied().find(|(_, tag)| {
                version(tag).is_none_or(|(family, current)| !tagged.iter().any(|(_, other)| {
                    version(other).is_some_and(|(other_family, other_version)| {
                        family == other_family && current < other_version
                    })
                }))
            });
            let before = latest.and_then(|(_, tag)| {
                let tags: Vec<_> = tagged.iter().map(|(_, tag)| tag.as_str()).collect();
                prev_tag(&tags, tag)
            });
            let since = latest.map(|(r, _)| r.recorded_at);
            let installed = match (latest, full.as_deref()) {
                (None, Some(full)) => installs.get(full).cloned(),
                _ => None,
            };
            let in_clone = latest
                .zip(repo.as_deref())
                .and_then(|((_, tag), name)| TagInClone::find(cfg, name, tag, before.as_deref()));
            let unshipped = |p: &Pr| match (&in_clone, p.merge_sha.as_deref()) {
                _ if installed.is_some() => p.merged_at.is_some() && !installed_prs.contains(&p.url),
                (Some(c), Some(m)) => c.lacks(p, m),
                _ => p.merged_at.is_some_and(|m| since.is_none_or(|s| m > s)),
            };
            let mut merged_since: BTreeMap<String, Vec<Pr>> = BTreeMap::new();
            let mut all = BTreeSet::new();
            for p in merged
                .iter()
                .filter(|p| full.as_deref().is_some_and(|repo| p.repo.eq_ignore_ascii_case(repo)) && unshipped(p))
            {
                all.insert(p.url.clone());
                merged_since.entry(p.base.clone().unwrap_or_else(|| "unknown".into())).or_default().push(p.clone());
            }
            for prs in merged_since.values_mut() {
                prs.sort_by_key(|p| std::cmp::Reverse(p.merged_at));
                prs.truncate(MERGED_SHOWN);
            }
            ServiceStatus {
                key: key.clone(),
                repo,
                tag: latest.map(|(_, t)| t.clone()),
                release_id: latest.map(|(r, _)| r.id.clone()),
                recorded_at: since,
                verified_at: latest.and_then(|(r, _)| r.verified_at),
                before,
                merged_since,
                installed,
                unshipped: all,
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_checkout_names_its_repo_by_its_origin() {
        let mut gh = crate::gh::GhConfig { owner: "acme".into(), ..Default::default() };
        gh.repos.insert("engineering".into(), "acme-engineering".into());
        gh.repos.insert("desktop".into(), "otherowner/loom".into());
        for url in [
            "https://github.com/acme/acme-engineering.git",
            "git@github.com:acme/acme-engineering.git",
            "https://github.com/Acme/acme-engineering",
        ] {
            assert_eq!(repo_of_remote(&gh, url).as_deref(), Some("engineering"), "{url}");
        }
        assert_eq!(repo_of_remote(&gh, "git@github.com:otherowner/loom.git").as_deref(), Some("desktop"));
        assert_eq!(repo_of_remote(&gh, "https://github.com/someone/loom.git"), None, "a mirror is not the repo");
        assert_eq!(repo_of_remote(&gh, "https://gitlab.com/acme/acme-engineering.git"), None);
        let ghes = crate::gh::GhConfig { host: "github.acme.example".into(), ..gh.clone() };
        assert_eq!(repo_of_remote(&ghes, "git@github.acme.example:otherowner/loom.git").as_deref(), Some("desktop"));
        assert_eq!(repo_of_remote(&ghes, "git@github.com:otherowner/loom.git"), None, "another host");
    }

    /// CER-784: a clone under the clones directory whose origin is another owner's `loom` is not the configured one.
    #[test]
    fn a_clone_of_another_owners_same_named_repo_is_refused() {
        let root = std::env::temp_dir().join(format!("loom-origin-check-{}", std::process::id()));
        let dir = root.join("loom");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap().status.success());
        run(&["init", "-q"]);
        let mut gh = crate::gh::GhConfig { owner: "acme".into(), clones: Some(root.display().to_string()), ..Default::default() };
        gh.repos.insert("desktop".into(), "otherowner/loom".into());
        assert_eq!(repo_of_checkout(&gh, &dir).as_deref(), Some("desktop"), "no origin: its place names it");
        assert!(check_origin(&gh, &dir, "otherowner/loom").is_ok());
        run(&["remote", "add", "origin", "git@github.com:someone/loom.git"]);
        assert_eq!(repo_of_checkout(&gh, &dir), None, "another owner's loom, though it sits where loom's clone goes");
        let e = check_origin(&gh, &dir, "otherowner/loom").unwrap_err();
        assert!(e.message.contains("is a clone of someone/loom"), "{}", e.message);
        run(&["remote", "set-url", "origin", "https://github.com/OtherOwner/loom.git"]);
        assert_eq!(repo_of_checkout(&gh, &dir).as_deref(), Some("desktop"));
        assert!(check_origin(&gh, &dir, "otherowner/loom").is_ok());
        // With an Enterprise Server configured, a github.com origin is another host's repo, not a missing origin:
        // the clone's place never names it.
        let ghes = crate::gh::GhConfig { host: "github.acme.example".into(), ..gh.clone() };
        assert_eq!(repo_of_checkout(&ghes, &dir), None, "a github.com clone is not the Enterprise repo");
        assert!(check_origin(&ghes, &dir, "otherowner/loom").is_err());
        run(&["remote", "set-url", "origin", "/srv/mirrors/loom.git"]);
        assert_eq!(repo_of_checkout(&ghes, &dir).as_deref(), Some("desktop"), "a local path is no remote host");
        // A host with no dot is a network remote too, whichever form names it.
        for remote in ["git@gitbox:otherowner/loom.git", "ssh://git@gitbox/otherowner/loom.git", "gitbox:otherowner/loom"] {
            run(&["remote", "set-url", "origin", remote]);
            assert_eq!(repo_of_checkout(&ghes, &dir), None, "{remote}");
        }
        // The refusal names the host and repo, never what else the URL carries.
        run(&["remote", "set-url", "origin", "https://someone:example-password@github.com/someone/loom.git?x=1"]);
        let e = check_origin(&ghes, &dir, "otherowner/loom").unwrap_err();
        assert!(e.message.contains("a clone of github.com/someone/loom,"), "{}", e.message);
        assert!(!e.message.contains("example-password") && !e.message.contains("someone:"), "{}", e.message);
        // The configured repo stays itself with a credential, a port or another capitalisation of its host.
        for remote in [
            "https://x-access-token:example-password@github.com/otherowner/loom.git",
            "ssh://git@github.com:22/otherowner/loom",
            "https://GitHub.com/otherowner/loom",
        ] {
            run(&["remote", "set-url", "origin", remote]);
            assert_eq!(repo_of_checkout(&gh, &dir).as_deref(), Some("desktop"), "{remote}");
            assert!(check_origin(&gh, &dir, "otherowner/loom").is_ok(), "{remote}");
        }
        // A remote git connects to elsewhere is not the configured repo, however it ends.
        for remote in ["https://evil.example?@github.com/otherowner/loom", "https://evil.example#@github.com/otherowner/loom"] {
            run(&["remote", "set-url", "origin", remote]);
            assert_eq!(repo_of_checkout(&gh, &dir), None, "{remote}");
            assert!(check_origin(&gh, &dir, "otherowner/loom").is_err(), "{remote}");
        }
        // An Enterprise host with a port is the configured host.
        let ported = crate::gh::GhConfig { host: "ghe.example:8443".into(), ..gh.clone() };
        run(&["remote", "set-url", "origin", "https://ghe.example:8443/otherowner/loom.git"]);
        assert_eq!(repo_of_checkout(&ported, &dir).as_deref(), Some("desktop"));
        let _ = std::fs::remove_dir_all(&root);
    }

    use super::*;

    #[test]
    fn previous_tag_by_version_and_prefix() {
        let tags = ["rel-v0.3.9", "rel-v0.3.18", "rel-v0.3.19", "ent-v0.3.18", "rel-v0.3.20-rc1", "v0.1.2"];
        assert_eq!(prev_tag(&tags, "rel-v0.3.19").as_deref(), Some("rel-v0.3.18"));
        assert_eq!(prev_tag(&tags, "rel-v0.3.18").as_deref(), Some("rel-v0.3.9"));
        assert_eq!(prev_tag(&tags, "rel-v0.3.9"), None);
        assert_eq!(prev_tag(&["dns.v0.1.14", "dnsdev.v0.1.55"], "dns.v0.1.15").as_deref(), Some("dns.v0.1.14"));
    }

    #[test]
    fn log_records_name_prs_branches_and_lines() {
        let log = "a1\x1fMerge pull request #19 from acme/cer-110-loom-contract\x1fContract\x1e\n\
                   b2\x1ffeat: thing (#21)\x1fCloses CER-7\x1e\nc3\x1fchore: tidy\x1f\x1e";
        let r = parse_log(log);
        assert_eq!(r.commits, 3);
        assert_eq!(r.shas, vec!["a1", "b2", "c3"]);
        assert_eq!(r.prs, vec![19, 21]);
        assert_eq!(r.branches, vec!["cer-110-loom-contract"]);
        assert!(r.text.contains("Closes CER-7"));
    }

    /// CER-506: a later checked release of the same service and tag family covers an earlier one; another family,
    /// an older tag, or one service of two does not.
    #[test]
    fn a_later_checked_release_covers_earlier_ones() {
        let rel = |id: &str, tags: &[(&str, &str)]| {
            (id.to_string(), tags.iter().map(|(k, t)| (k.to_string(), t.to_string())).collect())
        };
        let releases = vec![
            rel("REL-1", &[("app", "rel-v0.3.9")]),
            rel("REL-2", &[("app", "rel-v0.3.10"), ("cm", "rel-v0.1.4")]),
            rel("REL-3", &[("infra", "obs.v0.9.1")]),
            rel("REL-4", &[("infra", "core.v0.8.1")]),
            rel("REL-5", &[("app", "rel-v0.3.12")]),
            rel("REL-6", &[("infra", "core.v0.8.2")]),
            rel("REL-7", &[("app", "rel-v0.3.2")]),
        ];
        let verified: BTreeSet<String> = ["REL-5".to_string(), "REL-6".to_string()].into();
        let checked = prod_checked(&releases, &verified);
        let ids: Vec<&str> = checked.iter().map(String::as_str).collect();
        assert_eq!(ids, vec!["REL-1", "REL-4", "REL-5", "REL-6", "REL-7"]);
        assert!(!checked.contains("REL-2"), "its cm tag has no later checks");
        assert!(!checked.contains("REL-3"), "another tag family of the same service");
        let none = prod_checked(&releases, &BTreeSet::new());
        assert!(none.is_empty());
    }

    #[test]
    fn tag_args() {
        let mut c = GhConfig::default();
        c.repos.insert("cm".into(), "acme-cert-manager".into());
        let a = parse_tag_arg(&c, "cm=rel-v0.1.16..rel-v0.1.17").unwrap();
        assert_eq!((a.prev.as_deref(), a.tag.as_str()), (Some("rel-v0.1.16"), "rel-v0.1.17"));
        assert!(parse_tag_arg(&c, "cm=--upload-pack=x").is_err());
        assert!(parse_tag_arg(&c, "zz=v1").is_err());
    }

    /// With no earlier tag, a first tag reads its whole history only when allowed (a key that has no
    /// release at all); otherwise it asks for the range.
    #[test]
    fn a_first_tag_reads_its_whole_history_only_when_allowed() {
        let dir = std::env::temp_dir().join(format!("loom-first-tag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(&dir)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["commit", "-q", "--allow-empty", "-m", "first"]);
        git(&["commit", "-q", "--allow-empty", "-m", "feat: alerts (#12)"]);
        git(&["tag", "rel-v0.1.0"]);
        let arg = TagArg { key: "app".into(), repo: "acme-app".into(), prev: None, tag: "rel-v0.1.0".into() };
        let (prev, range) = read_tag_range(&dir, &arg, &[], true).unwrap();
        assert_eq!((prev.as_str(), range.commits, range.prs.as_slice()), ("", 2, &[12][..]));
        let refused = read_tag_range(&dir, &arg, &["edge.v0.1.0"], false).unwrap_err();
        assert!(refused.message.contains("no earlier tag than rel-v0.1.0"), "{}", refused.message);
        // An older local tag that never deployed doesn't start a service's first release; a manual record uses it.
        git(&["commit", "-q", "--allow-empty", "-m", "feat: search (#13)"]);
        git(&["tag", "rel-v0.2.0"]);
        let arg = TagArg { tag: "rel-v0.2.0".into(), ..arg };
        let (prev, range) = read_tag_range(&dir, &arg, &[], true).unwrap();
        assert_eq!((prev.as_str(), range.prs.as_slice()), ("", &[12, 13][..]), "the whole history");
        let (prev, range) = read_tag_range(&dir, &arg, &[], false).unwrap();
        assert_eq!((prev.as_str(), range.prs.as_slice()), ("rel-v0.1.0", &[13][..]));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// `release installed`: the items an install shipped and the PRs that carried them.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Installed {
    pub repo: String,
    pub sha: String,
    pub prs: Vec<String>,
    pub work_ids: Vec<String>,
}

/// The `[gh.repos]` key of a checkout, identified by its GitHub origin, or by its location under the clones
/// directory when it has no remote origin. CER-784: a GitHub origin no entry names is no configured repo, wherever
/// the clone sits (a same-named repo of another owner would be counted as the configured one), and neither is an
/// origin on another host (github.com while `[gh] host` is an Enterprise Server).
pub fn repo_of_checkout(gh: &super::GhConfig, dir: &Path) -> Option<String> {
    match origin(gh, dir) {
        Origin::Ours(slug) => gh.resolve(&slug).map(|(key, _)| key),
        Origin::Elsewhere(_) => None,
        Origin::Absent => {
            let abs = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
            gh.repo_for_path(&abs.to_string_lossy()).and_then(|name| gh.resolve(&name).map(|(key, _)| key))
        }
    }
}

/// A checkout's `origin`: on this GitHub (`owner/name`), a remote somewhere else, or none (no origin, or a local path).
enum Origin {
    Ours(String),
    Elsewhere(String),
    Absent,
}

fn origin(gh: &super::GhConfig, dir: &Path) -> Origin {
    let Ok(url) = git(dir, &["remote", "get-url", "origin"]) else { return Origin::Absent };
    let url = url.trim();
    if let Some(slug) = remote_slug(gh, url) {
        return Origin::Ours(slug);
    }
    match remote_parts(url) {
        Some((host, path)) => Origin::Elsewhere(format!("{host}/{path}")),
        None => Origin::Absent,
    }
}

/// The host and repository path of a network remote (`scheme://[user@]host[:port]/path`, or scp-style
/// `[user@]host:path`), with no user, password, port, query or `.git`; None for a local path (`/srv/x.git`,
/// `./x`, `C:\x`, `file://...`).
fn remote_parts(url: &str) -> Option<(&str, &str)> {
    let (authority, path) = match url.split_once("://") {
        Some((scheme, _)) if scheme.eq_ignore_ascii_case("file") => return None,
        Some((_, rest)) => {
            // The authority ends where a client ends it, at the first `/`, `?` or `#`; a backslash is no remote.
            if rest.contains('\\') {
                return None;
            }
            match rest.find(['/', '?', '#']) {
                Some(end) if rest[end..].starts_with('/') => (&rest[..end], &rest[end + 1..]),
                Some(end) => (&rest[..end], ""),
                None => (rest, ""),
            }
        }
        None => {
            let (before, after) = url.split_once(':')?;
            // A drive letter (`C:\x`) or a path with a colon later on is no scp-style remote.
            if before.len() < 2 || before.contains(['/', '\\']) {
                return None;
            }
            (before, after)
        }
    };
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = host.split(':').next().filter(|h| !h.is_empty())?;
    let path = path.split(['?', '#']).next().unwrap_or_default().trim_matches('/');
    Some((host, path.strip_suffix(".git").unwrap_or(path)))
}

/// CER-784: refuses a checkout whose origin is another repo than `full` (`owner/name`), on this GitHub or anywhere
/// else; one with no remote origin passes.
pub fn check_origin(gh: &super::GhConfig, dir: &Path, full: &str) -> Result<()> {
    let other = match origin(gh, dir) {
        Origin::Ours(slug) if !slug.eq_ignore_ascii_case(full) => slug,
        Origin::Elsewhere(url) => url,
        _ => return Ok(()),
    };
    Err(Error::refused(format!(
        "{} is a clone of {other}, not of {full} as [gh.repos] names it: point it at {full} or fix the entry",
        dir.display()
    )))
}

/// The `owner/name` of a remote on github.com or `[gh] host`, in any form git takes (https, ssh with a user or port,
/// scp), whatever credentials it carries and however its host is capitalised.
pub fn remote_slug(gh: &super::GhConfig, url: &str) -> Option<String> {
    let ep = super::api::Endpoints::for_host(&gh.host).ok()?;
    let ours = ep.web.split_once("://").map_or(ep.web.as_str(), |(_, h)| h);
    let ours = ours.split(':').next().unwrap_or(ours);
    let (host, path) = remote_parts(url)?;
    let (owner, name) = path.split_once('/')?;
    (host.eq_ignore_ascii_case(ours) && super::is_slug(owner) && super::is_slug(name)).then(|| path.to_string())
}

#[cfg(test)]
fn repo_of_remote(gh: &super::GhConfig, url: &str) -> Option<String> {
    remote_slug(gh, url).and_then(|full| gh.resolve(&full).map(|(key, _)| key))
}

pub fn rev_parse(dir: &Path, rev: &str) -> Result<String> {
    Ok(git(dir, &["rev-parse", "--verify", &format!("{rev}^{{commit}}")])?.trim().to_string())
}

/// Whether `head` contains the merge commit `merge` (false when the clone doesn't have it).
pub fn contains(dir: &Path, head: &str, merge: Option<&str>) -> bool {
    let Some(m) = merge else { return false };
    super::cmd::git(dir, &["merge-base", "--is-ancestor", m, head], super::cmd::GIT_DEADLINE)
        .is_ok_and(|o| o.status.success())
}

/// Merged PRs on items in `repo` (owner/name) that no install has named yet.
pub fn not_installed(r: &dyn Reader, repo: &str) -> Result<Vec<Pr>> {
    let mut out = Vec::new();
    for p in r.prs(&PrQuery { states: vec![PrState::Merged], ..Default::default() })? {
        if !p.repo.eq_ignore_ascii_case(repo) || p.merge_sha.is_none() || p.work_id.is_none() {
            continue;
        }
        let mut done = true;
        for w in p.work_id.iter().chain(&p.also_work) {
            let q = EventQuery {
                kinds: vec![ty::INSTALL_RECORDED.to_string()],
                work_id: Some(w.clone()),
                ..Default::default()
            };
            done &= r
                .events(&q)?
                .iter()
                .any(|e| e.data.get("prs").and_then(|v| v.as_array()).is_some_and(|a| a.iter().any(|u| u == &p.url)));
        }
        if !done {
            out.push(p);
        }
    }
    Ok(out)
}

/// One `install.recorded` per item the installed PRs deliver, naming those PRs.
pub fn installed(tx: &mut dyn Tx, ctx: &Ctx, repo: &str, sha: &str, prs: &[Pr]) -> Result<Installed> {
    let mut by_work: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for p in prs {
        for w in p.work_id.iter().chain(&p.also_work) {
            by_work.entry(w.clone()).or_default().push(p.url.clone());
        }
    }
    for (w, urls) in &by_work {
        let ev = ctx
            .event(ty::INSTALL_RECORDED)
            .work(Some(w))
            .subject(format!("{repo}@{sha}"))
            .data(serde_json::json!({"repo": repo, "sha": sha, "prs": urls}))
            .dedupe(format!("{}:{repo}:{sha}:{w}", ty::INSTALL_RECORDED));
        ops::emit(tx, ctx, ev)?;
    }
    Ok(Installed {
        repo: repo.to_string(),
        sha: sha.to_string(),
        prs: prs.iter().map(|p| p.url.clone()).collect(),
        work_ids: by_work.into_keys().collect(),
    })
}

/// `release rollback`: a release and the services' rollback steps it stored.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RollbackFound {
    pub release: Release,
    pub services: BTreeMap<String, Rollback>,
    /// Services in the release recorded with no `[rollback]` steps.
    pub missing: Vec<String>,
}

/// The rollback of a release (`REL-n`, every service in it), or of a service's latest release.
pub fn rollback_for(r: &dyn Reader, cfg: &crate::config::Config, target: &str) -> Result<RollbackFound> {
    let releases = r.releases()?;
    let (release, only) = if target.starts_with("REL-") {
        let rel = releases.into_iter().find(|x| x.id == target).ok_or_else(|| Error::not_found("release", target))?;
        (rel, None)
    } else {
        let (key, _) = cfg
            .gh
            .resolve_service(target)
            .ok_or_else(|| Error::usage(format!("{target} is not a release id or a [gh.repos] service")))?;
        let rel = releases
            .into_iter()
            .rev()
            .find(|x| x.tags.contains_key(&key))
            .ok_or_else(|| Error::usage(format!("{key} has no recorded release")))?;
        (rel, Some(key))
    };
    let keys: Vec<&String> = release.tags.keys().filter(|k| only.as_ref().is_none_or(|o| o == *k)).collect();
    let services = keys.iter().filter_map(|k| release.rollback.get(*k).map(|r| ((*k).clone(), r.clone()))).collect();
    let missing = keys.into_iter().filter(|k| !release.rollback.contains_key(*k)).cloned().collect();
    Ok(RollbackFound { release, services, missing })
}
