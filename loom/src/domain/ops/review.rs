//! Review built into loom (CER-233): one effective review profile per repo, composed from layers, and the token-lean
//! brief a reviewer gets for one PR. The layers, each line tagged with where it came from:
//! 1. loom's built-in default (`loom/review.md`), so review works in a project with no setup;
//! 2. the repo's own `REVIEW.md`, read from its clone, never copied or rewritten; `AGENTS.md`, `CLAUDE.md` and the
//!    other project setup files are pointed at, with the sections that name the PR's paths;
//! 3. the owner's edits on the board (`review.profile_set` events, so every version is kept), for a repo with no
//!    `REVIEW.md`.
//!
//! A line (a bullet with its continuation, or a paragraph) whose backticked words are all paths applies only to a PR
//! that changes one of them; a line led by `low:`, `medium:` or `high:` applies only to that tier.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Ctx, emit};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::model::Pr;
use crate::error::{Error, ErrorCode, Result};
use crate::gh::gate::glob_match;
use crate::store::{EventQuery, Reader, Tx};

pub const BUILT_IN: &str = include_str!("../../../review.md");
/// A board edit is a short profile; this is a ceiling, not a target.
pub const MAX_BYTES: usize = 16 * 1024;
/// Repo files larger than this are pointed at, not read.
const MAX_FILE: usize = 64 * 1024;
const POINTED: [&str; 4] = ["AGENTS.md", "CLAUDE.md", "CONTRIBUTING.md", ".cursor/rules"];
const SKILLS: &str = ".claude/skills";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Low,
    Medium,
    High,
}

impl Tier {
    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Low => "low",
            Tier::Medium => "medium",
            Tier::High => "high",
        }
    }
}

/// `[review]`: the files that put a PR in a tier. A PR's tier is its highest file's; a file that matches nothing
/// is medium, and `low` needs every file to match it.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ReviewConfig {
    #[serde(default)]
    pub high: TierSelect,
    #[serde(default)]
    pub medium: TierSelect,
    #[serde(default)]
    pub low: TierSelect,
    #[serde(default)]
    pub external: ExternalReviewer,
}

/// An optional second-model reviewer (`loom review external`): `command` is a shell line in which `{brief}`,
/// `{repo}`, `{out}` and `{model}` are replaced, quoted; it writes the review to `{out}` and exits 3 when its model
/// is unavailable. Unset, reviews use a fresh Claude subagent.
#[derive(Clone, Debug, Deserialize)]
pub struct ExternalReviewer {
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub model: String,
    #[serde(default = "default_review_timeout")]
    pub timeout: String,
}

fn default_review_timeout() -> String {
    "30m".into()
}

impl Default for ExternalReviewer {
    fn default() -> ExternalReviewer {
        ExternalReviewer { command: String::new(), model: String::new(), timeout: default_review_timeout() }
    }
}

/// `paths` are globs over the changed files; `domains` add `[domain.X] paths`.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct TierSelect {
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub domains: Vec<String>,
}

impl TierSelect {
    /// The selector that matches `file`: a domain name or the glob.
    fn matched(&self, cfg: &Config, file: &str) -> Option<String> {
        if let Some(p) = self.paths.iter().find(|p| glob_match(p, file)) {
            return Some(p.clone());
        }
        self.domains
            .iter()
            .find(|d| cfg.domain.get(*d).is_some_and(|dc| dc.paths.iter().any(|p| glob_match(p, file))))
            .map(|d| format!("{d} domain"))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TierVerdict {
    pub tier: Tier,
    /// Why, a few files at most: "high: src/billing/x.ts (billing domain)".
    pub why: Vec<String>,
}

const WHY_MAX: usize = 4;

/// The tier of a change from its files, never from its author. An unknown or cut-short list is high: the unseen
/// files could be anywhere.
pub fn tier(cfg: &Config, files: &[String], changed: Option<u32>) -> TierVerdict {
    if files.is_empty() || changed.is_some_and(|n| n as usize > files.len()) {
        let why = match changed {
            Some(n) if !files.is_empty() => format!("high: GitHub lists {} of {n} files", files.len()),
            _ => "high: the changed files are not synced yet".to_string(),
        };
        return TierVerdict { tier: Tier::High, why: vec![why] };
    }
    let r = &cfg.review;
    let per_file: Vec<(Tier, &String, String)> = files
        .iter()
        .map(|f| {
            if let Some(m) = r.high.matched(cfg, f) {
                (Tier::High, f, m)
            } else if let Some(m) = r.medium.matched(cfg, f) {
                (Tier::Medium, f, m)
            } else if let Some(m) = r.low.matched(cfg, f) {
                (Tier::Low, f, m)
            } else {
                (Tier::Medium, f, "code".to_string())
            }
        })
        .collect();
    let tier = per_file.iter().map(|(t, _, _)| *t).max().unwrap_or(Tier::Medium);
    let at: Vec<&(Tier, &String, String)> = per_file.iter().filter(|(t, _, _)| *t == tier).collect();
    let mut why: Vec<String> = at.iter().take(WHY_MAX).map(|(t, f, m)| format!("{}: {f} ({m})", t.as_str())).collect();
    if at.len() > WHY_MAX {
        why.push(format!("and {} more {} files", at.len() - WHY_MAX, tier.as_str()));
    }
    TierVerdict { tier, why }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layer {
    /// loom's built-in default.
    Default,
    /// The repo's `REVIEW.md`.
    Repo,
    /// The owner's board edit, for a repo with no `REVIEW.md`.
    Board,
    /// A project setup file loom points at (`AGENTS.md`, `CLAUDE.md`, skills, rules).
    Pointer,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub text: String,
    /// The paths the line is about; empty, it applies to every PR.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<Tier>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Section {
    pub heading: String,
    pub layer: Layer,
    /// Where it came from: "loom default", "REVIEW.md", "board v3 by owner", "AGENTS.md".
    pub source: String,
    pub lines: Vec<Line>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Edit {
    pub version: u32,
    pub by: String,
    pub at: Ts,
    pub why: Option<String>,
    pub body_md: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub repo: String,
    pub name: String,
    /// The repo layer in force: `repo` (REVIEW.md), `board`, or none (the default alone).
    pub layer: Option<Layer>,
    /// The project files found, as pointed at: `AGENTS.md (212 lines)`, `.claude/skills (3)`.
    pub files: Vec<String>,
    /// No clone under `[gh] clones`: only the default and board layers apply.
    pub no_clone: bool,
    pub sections: Vec<Section>,
    /// Board edits, oldest first.
    pub edits: Vec<Edit>,
    /// Whether a board edit is used: false while the repo has `REVIEW.md` (change that file with a PR).
    pub editable: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Brief {
    pub pr: String,
    pub label: String,
    pub head: Option<String>,
    pub repo: String,
    #[serde(flatten)]
    pub tier: TierVerdict,
    pub files: usize,
    pub sections: Vec<Section>,
    /// Lines in the brief, and in the whole profile it was cut from.
    pub lines: usize,
    pub profile_lines: usize,
}

/// One repo's files as its clone has them at `rev` (falling back to the working tree), read-only.
pub struct RepoTree {
    dir: PathBuf,
    rev: Option<String>,
}

impl RepoTree {
    /// The clone of `name`, at the first of `revs` it has; None without a clone.
    pub fn open(cfg: &Config, name: &str, revs: &[String]) -> Option<RepoTree> {
        let dir = cfg.gh.clone_dir(name).ok().filter(|d| d.is_dir())?;
        // A folder that isn't a clone of its own is read as files: git would answer for an enclosing repo.
        let own = dir.join(".git").exists();
        let rev = revs
            .iter()
            .find(|r| {
                own && safe_rev(r)
                    && git(&dir, &["rev-parse", "--verify", "--quiet", &format!("{r}^{{commit}}")]).is_some()
            })
            .cloned();
        Some(RepoTree { dir, rev })
    }

    /// The working tree at `dir` as it is on disk: a worktree an agent edits in.
    pub fn at(dir: &Path) -> RepoTree {
        RepoTree { dir: dir.to_path_buf(), rev: None }
    }

    pub(crate) fn read(&self, path: &str) -> Option<String> {
        let text = match &self.rev {
            Some(rev) => git(&self.dir, &["show", &format!("{rev}:{path}")])?,
            None => self.read_file(path)?,
        };
        (text.len() <= MAX_FILE).then_some(text)
    }

    /// A regular file of the working tree, at most `MAX_FILE` + 1 bytes of it: a link that leaves the tree or names
    /// a device, a pipe or a directory is not read.
    fn read_file(&self, path: &str) -> Option<String> {
        use std::io::Read;
        let root = std::fs::canonicalize(&self.dir).ok()?;
        let real = std::fs::canonicalize(self.dir.join(path)).ok()?;
        if !real.starts_with(&root) || !std::fs::metadata(&real).ok()?.is_file() {
            return None;
        }
        let f = std::fs::File::open(&real).ok()?;
        if !f.metadata().ok()?.is_file() {
            return None;
        }
        let mut text = String::new();
        f.take(MAX_FILE as u64 + 1).read_to_string(&mut text).ok()?;
        Some(text)
    }

    /// Entries directly under `dir` (files and directories), sorted.
    pub(crate) fn list(&self, dir: &str) -> Vec<String> {
        let mut out: Vec<String> = match &self.rev {
            Some(rev) => git(&self.dir, &["ls-tree", "--name-only", &format!("{rev}:{dir}")])
                .map(|s| s.lines().map(str::to_string).collect())
                .unwrap_or_default(),
            None => std::fs::read_dir(self.dir.join(dir))
                .map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
                .unwrap_or_default(),
        };
        out.sort();
        out
    }

    fn exists(&self, path: &str) -> bool {
        match &self.rev {
            Some(rev) => git(&self.dir, &["cat-file", "-e", &format!("{rev}:{path}")]).is_some(),
            None => self.dir.join(path).exists(),
        }
    }
}

fn safe_rev(r: &str) -> bool {
    !r.is_empty()
        && !r.starts_with('-')
        && !r.contains("..")
        && r.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Markdown as sections of lines. A `#` title is dropped; `##` and deeper headings start sections.
pub fn parse(text: &str, layer: Layer, source: &str) -> Vec<Section> {
    let mut sections: Vec<Section> = Vec::new();
    let mut unit: Vec<&str> = Vec::new();
    let section = |sections: &mut Vec<Section>, heading: &str| {
        sections.push(Section { heading: heading.to_string(), layer, source: source.to_string(), lines: Vec::new() });
    };
    let flush = |sections: &mut Vec<Section>, unit: &mut Vec<&str>| {
        if unit.is_empty() {
            return;
        }
        if sections.is_empty() {
            sections.push(Section { heading: String::new(), layer, source: source.to_string(), lines: Vec::new() });
        }
        let text = unit.join("\n");
        unit.clear();
        let line = line_of(&text);
        sections.last_mut().expect("pushed").lines.push(line);
    };
    let mut fenced = false;
    for raw in text.lines() {
        let t = raw.trim_end();
        if t.trim_start().starts_with("```") {
            fenced = !fenced;
            unit.push(t);
            continue;
        }
        if fenced {
            unit.push(t);
            continue;
        }
        if let Some(h) = t.strip_prefix('#') {
            flush(&mut sections, &mut unit);
            if h.starts_with('#') {
                section(&mut sections, h.trim_start_matches('#').trim());
            }
            continue;
        }
        if t.trim().is_empty() {
            flush(&mut sections, &mut unit);
            continue;
        }
        let top_bullet = is_bullet(t) && !t.starts_with([' ', '\t']);
        if top_bullet {
            flush(&mut sections, &mut unit);
        }
        unit.push(t);
    }
    flush(&mut sections, &mut unit);
    sections.retain(|s| !s.lines.is_empty());
    sections
}

fn is_bullet(t: &str) -> bool {
    let s = t.trim_start();
    s.starts_with("- ")
        || s.starts_with("* ")
        || s.split_once(". ").is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

fn line_of(text: &str) -> Line {
    let lead = text.trim_start().trim_start_matches(['-', '*', ' ']).trim_start_matches("**").to_ascii_lowercase();
    let tier = [Tier::Low, Tier::Medium, Tier::High]
        .into_iter()
        .find(|t| lead.strip_prefix(t.as_str()).is_some_and(|rest| rest.trim_start_matches("**").starts_with(':')));
    let words = backticked(text);
    let paths: Vec<String> = if !words.is_empty() && words.iter().all(|w| path_like(w)) {
        words.iter().map(|w| w.to_string()).collect()
    } else {
        Vec::new()
    };
    Line { text: text.to_string(), paths, tier }
}

fn backticked(text: &str) -> Vec<&str> {
    text.split('`').skip(1).step_by(2).filter(|w| !w.is_empty()).collect()
}

fn path_like(w: &str) -> bool {
    !w.contains(char::is_whitespace)
        && !w.contains("://")
        && !w.contains(['=', '$', '<', '>', '|', ';', '(', ')', '{', '}', '"', '\''])
        && (w.contains('/') || w.contains('*'))
}

/// A path word as people write it matches the file at the root or at any directory below: `dto/payment/**` matches
/// `src/main/java/dto/payment/A.java`; `aks-helm/` is the directory; `/x` is anchored at the root.
pub fn path_matches(word: &str, file: &str) -> bool {
    let w = word.trim_start_matches("./");
    let w = if w.ends_with('/') { format!("{w}**") } else { w.to_string() };
    if let Some(anchored) = w.strip_prefix('/') {
        return glob_match(anchored, file);
    }
    if !w.contains('/') {
        return file.rsplit('/').next().is_some_and(|base| glob_match(&w, base));
    }
    let parts: Vec<&str> = file.split('/').collect();
    (0..parts.len()).any(|i| glob_match(&w, &parts[i..].join("/")))
}

fn applies(line: &Line, tier: Tier, files: &[String]) -> bool {
    line.tier.is_none_or(|t| t == tier)
        && (line.paths.is_empty() || line.paths.iter().any(|p| files.iter().any(|f| path_matches(p, f))))
}

/// Every board edit of `repo`, oldest first.
pub fn edits(r: &dyn Reader, repo: &str) -> Result<Vec<Edit>> {
    Ok(edits_from(r, Some(repo))?.remove(repo).unwrap_or_default())
}

/// Every repo's board edits, oldest first, from one query.
pub fn all_edits(r: &dyn Reader) -> Result<BTreeMap<String, Vec<Edit>>> {
    edits_from(r, None)
}

fn edits_from(r: &dyn Reader, repo: Option<&str>) -> Result<BTreeMap<String, Vec<Edit>>> {
    let evs = r.events(&EventQuery {
        kinds: vec![ty::REVIEW_PROFILE_SET.to_string()],
        subject: repo.map(str::to_string),
        ..Default::default()
    })?;
    let mut out: BTreeMap<String, Vec<Edit>> = BTreeMap::new();
    for e in &evs {
        let Some(key) = e.subject.clone() else { continue };
        let list = out.entry(key).or_default();
        list.push(Edit {
            version: list.len() as u32 + 1,
            by: e.actor_id.clone(),
            at: e.ts,
            why: e.data.get("why").and_then(|w| w.as_str()).map(str::to_string),
            body_md: e.data.get("body_md").and_then(|b| b.as_str()).unwrap_or_default().to_string(),
        });
    }
    Ok(out)
}

fn repo_of(cfg: &Config, repo: &str) -> Result<(String, String)> {
    cfg.gh.resolve_service(repo).ok_or_else(|| {
        let keys: Vec<&str> = cfg.gh.repos.keys().map(String::as_str).collect();
        Error::usage(format!("{repo} is not a repo in loom.toml [gh.repos] ({})", keys.join(", ")))
    })
}

/// The effective profile of the repo `key` (named `name`), its clone read through `tree`. `files` and `tier`, when
/// given, are the PR's: the AGENTS.md and CLAUDE.md sections that name its paths are pointed at.
pub fn compose(key: &str, name: &str, tree: Option<&RepoTree>, edits: Vec<Edit>, files: &[String]) -> Profile {
    let mut sections = parse(BUILT_IN, Layer::Default, "loom default");
    let review_md = tree.and_then(|t| t.read("REVIEW.md"));
    let layer = if let Some(text) = &review_md {
        sections.extend(parse(text, Layer::Repo, "REVIEW.md"));
        Some(Layer::Repo)
    } else {
        match edits.last().filter(|e| !e.body_md.trim().is_empty()) {
            Some(e) => {
                let source = format!("board v{} by {}", e.version, e.by);
                sections.extend(parse(&e.body_md, Layer::Board, &source));
                Some(Layer::Board)
            }
            None => None,
        }
    };
    let mut found = Vec::new();
    let mut pointers = Vec::new();
    if let Some(t) = tree {
        for f in POINTED {
            if let Some(text) = t.read(f) {
                let n = text.lines().count();
                found.push(format!("{f} ({n} line{})", if n == 1 { "" } else { "s" }));
                pointers.push(Line {
                    text: format!("Read `{f}`: the repo's own rules bind this review."),
                    paths: vec![],
                    tier: None,
                });
                pointers.extend(named_sections(f, &text, files));
            } else if t.exists(f) {
                found.push(f.to_string());
                pointers.push(Line { text: format!("Read `{f}`."), paths: vec![], tier: None });
            }
        }
        let skills = t.list(SKILLS);
        if !skills.is_empty() {
            found.push(format!("{SKILLS} ({})", skills.len()));
            pointers.push(Line {
                text: format!("Project skills in `{SKILLS}`: {}.", skills.join(", ")),
                paths: vec![],
                tier: None,
            });
        }
    }
    if !pointers.is_empty() {
        sections.push(Section {
            heading: "Project files".to_string(),
            layer: Layer::Pointer,
            source: "the repo".to_string(),
            lines: pointers,
        });
    }
    Profile {
        repo: key.to_string(),
        name: name.to_string(),
        layer,
        files: found,
        no_clone: tree.is_none(),
        sections,
        editable: review_md.is_none(),
        edits,
    }
}

/// The `##` sections of a pointed-at file whose backticked paths match one of `files`, as pointers with lines.
pub(crate) fn named_sections(file: &str, text: &str, files: &[String]) -> Vec<Line> {
    if files.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut start: Option<(usize, &str)> = None;
    let lines: Vec<&str> = text.lines().collect();
    let close = |from: usize, heading: &str, to: usize, out: &mut Vec<Line>| {
        let body = lines[from..to].join("\n");
        let hits: Vec<&str> = backticked(&body)
            .into_iter()
            .filter(|w| path_like(w) && files.iter().any(|f| path_matches(w, f)))
            .collect();
        if let Some(first) = hits.first() {
            out.push(Line {
                text: format!("`{file}` § {heading} (lines {}-{to}) names `{first}`.", from + 1),
                paths: vec![],
                tier: None,
            });
        }
    };
    for (i, l) in lines.iter().enumerate() {
        if let Some(h) = l.strip_prefix("## ") {
            if let Some((from, heading)) = start {
                close(from, heading, i, &mut out);
            }
            start = Some((i, h.trim()));
        }
    }
    if let Some((from, heading)) = start {
        close(from, heading, lines.len(), &mut out);
    }
    out
}

/// The profile of every `[gh.repos]` repo, for the board. It reads the clones, so the server calls it off the
/// database thread with the edits it read.
pub fn profiles(cfg: &Config, mut edits: BTreeMap<String, Vec<Edit>>) -> Vec<Profile> {
    let head = ["origin/HEAD".to_string()];
    let jobs: Vec<_> = cfg
        .gh
        .repos
        .iter()
        .map(|(key, entry)| (key, crate::gh::GhConfig::repo_name(entry), edits.remove(key).unwrap_or_default()))
        .collect();
    // Each repo is a handful of git calls; read them side by side so the page doesn't wait on them in a row.
    std::thread::scope(|scope| {
        let handles: Vec<_> = jobs
            .into_iter()
            .map(|(key, name, e)| {
                let head = &head;
                scope.spawn(move || compose(key, name, RepoTree::open(cfg, name, head).as_ref(), e, &[]))
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    })
}

pub fn profile(cfg: &Config, repo: &str, edits: Vec<Edit>) -> Result<Profile> {
    let (key, name) = repo_of(cfg, repo)?;
    let tree = RepoTree::open(cfg, &name, &["origin/HEAD".to_string()]);
    Ok(compose(&key, &name, tree.as_ref(), edits, &[]))
}

/// The repo key of `repo` (a key, name or short name).
pub fn key_of(cfg: &Config, repo: &str) -> Result<String> {
    repo_of(cfg, repo).map(|(k, _)| k)
}

/// The reviewer's brief for a synced PR: the profile cut to the PR's tier and changed files.
pub fn brief(r: &dyn Reader, cfg: &Config, spec: &str) -> Result<Brief> {
    let url = super::proof::pr_url(cfg, spec)
        .ok_or_else(|| Error::usage(format!("not a PR: {spec:?} (a URL, owner/name#N or <repo key>#N)")))?;
    let pr = r.pr(&url)?.ok_or_else(|| {
        Error::new(ErrorCode::NotFound, format!("{url} is not synced; run `loom sync gh --pr {url}`"))
    })?;
    let name = pr.repo.rsplit('/').next().unwrap_or(&pr.repo).to_string();
    let key = cfg.gh.resolve(&pr.repo).map(|(k, _)| k).unwrap_or_else(|| name.clone());
    let revs: Vec<String> = pr.base.iter().map(|b| format!("origin/{b}")).chain(["origin/HEAD".to_string()]).collect();
    let tree = RepoTree::open(cfg, &name, &revs);
    Ok(brief_of(cfg, &pr, &key, &name, tree.as_ref(), edits(r, &key)?))
}

pub fn brief_of(cfg: &Config, pr: &Pr, key: &str, name: &str, tree: Option<&RepoTree>, edits: Vec<Edit>) -> Brief {
    let files = &pr.detail.files;
    let verdict = tier(cfg, files, pr.detail.changed_files);
    let profile = compose(key, name, tree, edits, files);
    let profile_lines = profile.sections.iter().map(|s| s.lines.len()).sum();
    let sections: Vec<Section> = profile
        .sections
        .into_iter()
        .map(|mut s| {
            s.lines.retain(|l| applies(l, verdict.tier, files));
            s
        })
        .filter(|s| !s.lines.is_empty())
        .collect();
    Brief {
        pr: pr.url.clone(),
        label: super::proof::label(cfg, pr),
        head: pr.head_sha.clone(),
        repo: key.to_string(),
        tier: verdict,
        files: files.len(),
        lines: sections.iter().map(|s| s.lines.len()).sum(),
        profile_lines,
        sections,
    }
}

/// The brief as Markdown, for a reviewer's prompt.
pub fn brief_text(b: &Brief) -> String {
    let head = b.head.as_deref().map(|h| &h[..h.len().min(10)]).unwrap_or("?");
    let mut out = format!("# Review brief: {} at {head}\n\nTier: **{}**", b.label, b.tier.tier.as_str());
    for w in &b.tier.why {
        out.push_str(&format!("\n- {w}"));
    }
    for s in &b.sections {
        let heading = if s.heading.is_empty() { "Notes" } else { &s.heading };
        out.push_str(&format!("\n\n## {heading} ({})\n", s.source));
        for l in &s.lines {
            out.push_str(&format!("{}\n", l.text));
        }
    }
    out.push_str(&format!(
        "\n{} of the profile's {} lines apply to these {} files (`loom review show {}` has the rest).",
        b.lines, b.profile_lines, b.files, b.repo
    ));
    out
}

/// The owner's board edit of `repo`'s profile, a new version; empty clears it. A repo with `REVIEW.md` is changed
/// through that file, so there is one source per repo.
pub fn set(tx: &mut dyn Tx, ctx: &Ctx, repo: &str, body: &str, why: Option<&str>) -> Result<Edit> {
    let ctx = ctx.as_owner("the review profile is the owner's: edit it on the board's Review page")?;
    let (key, name) = repo_of(ctx.cfg, repo)?;
    let body = body.trim_end();
    if body.len() > MAX_BYTES {
        return Err(Error::usage(format!("a review profile stays short: {} bytes is over {MAX_BYTES}", body.len())));
    }
    if RepoTree::open(ctx.cfg, &name, &["origin/HEAD".to_string()]).is_some_and(|t| t.read("REVIEW.md").is_some()) {
        return Err(Error::refused(format!(
            "{name} has REVIEW.md: change that file with a PR, so the repo keeps one source"
        )));
    }
    if edits(tx, &key)?.last().is_some_and(|e| e.body_md == body) {
        return Ok(edits(tx, &key)?.pop().expect("checked"));
    }
    let why = why.map(str::trim).filter(|w| !w.is_empty());
    let ev = ctx.event(ty::REVIEW_PROFILE_SET).subject(key.clone()).data(json!({"body_md": body, "why": why}));
    emit(tx, &ctx, ev)?;
    Ok(edits(tx, &key)?.pop().expect("just written"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_working_tree_reads_only_regular_files_inside_it_and_at_most_the_limit() {
        let base = std::env::temp_dir().join(format!("loom-tree-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let repo = base.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(base.join("outside.md"), "a file outside the repo").unwrap();
        std::fs::write(repo.join("AGENTS.md"), "## How we work\n").unwrap();
        std::os::unix::fs::symlink(base.join("outside.md"), repo.join("LEAK.md")).unwrap();
        std::os::unix::fs::symlink("AGENTS.md", repo.join("CLAUDE.md")).unwrap();
        std::os::unix::fs::symlink("/dev/zero", repo.join("ZERO.md")).unwrap();
        let tree = RepoTree::at(&repo);
        assert_eq!(tree.read("LEAK.md"), None, "a link out of the repo is not read");
        assert_eq!(tree.read("CLAUDE.md").as_deref(), Some("## How we work\n"), "a link inside it is");
        assert_eq!(tree.read("ZERO.md"), None, "a device is never read");
        std::fs::write(repo.join("BIG.md"), "x".repeat(MAX_FILE + 1)).unwrap();
        assert_eq!(tree.read("BIG.md"), None);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn path_words_match_at_any_directory() {
        assert!(path_matches("dto/payment/**", "src/main/java/com/x/dto/payment/A.java"));
        assert!(path_matches("aks-helm/", "aks-helm/templates/a.yaml"));
        assert!(path_matches("*Stripe*", "src/x/StripeClient.java"));
        assert!(path_matches("/docs/**", "docs/a.md"));
        assert!(!path_matches("/docs/**", "web/docs/a.md"));
        assert!(!path_matches("security/**", "src/insecurity/a.java"));
    }

    #[test]
    fn lines_scope_by_paths_and_tier() {
        let s = parse(
            "# Guide\n\nIntro line.\n\n## Always full review\n- `db/migration/**`\n- `security/**`, anything named `*Token*`\n\
             \n## Checks\n- `scripts/chart-test.sh` when `aks-helm/` changes.\n- `mvn -B test` with `DOCKER_HOST=x`.\n  more\n\
             - high: the full loop\n",
            Layer::Repo,
            "REVIEW.md",
        );
        assert_eq!(s.iter().map(|s| s.heading.as_str()).collect::<Vec<_>>(), vec!["", "Always full review", "Checks"]);
        let checks = &s[2].lines;
        assert_eq!(checks[0].paths, vec!["scripts/chart-test.sh", "aks-helm/"]);
        assert!(checks[1].paths.is_empty(), "a command is not a path");
        assert_eq!(checks[1].text, "- `mvn -B test` with `DOCKER_HOST=x`.\n  more");
        assert_eq!(checks[2].tier, Some(Tier::High));
        let files = vec!["src/security/Auth.java".to_string()];
        assert!(applies(&s[1].lines[1], Tier::Medium, &files));
        assert!(!applies(&s[1].lines[0], Tier::Medium, &files));
        assert!(!applies(&checks[2], Tier::Medium, &files));
        assert!(applies(&checks[2], Tier::High, &files));
        assert!(applies(&s[0].lines[0], Tier::Low, &[]));
    }

    #[test]
    fn the_built_in_profile_is_short_and_has_every_tier() {
        let s = parse(BUILT_IN, Layer::Default, "loom default");
        let lines: Vec<&Line> = s.iter().flat_map(|s| &s.lines).collect();
        assert!(lines.len() <= 20, "{} lines", lines.len());
        for t in [Tier::Low, Tier::Medium, Tier::High] {
            assert!(lines.iter().any(|l| l.tier == Some(t)), "{t:?}");
        }
    }

    #[test]
    fn agents_md_sections_that_name_the_files_are_pointed_at() {
        let text = "# A\n## Build\nrun it\n## Payments\nTouching `service/payment/**` needs the money tests.\n";
        let hit = named_sections("AGENTS.md", text, &["src/service/payment/Pay.java".to_string()]);
        assert_eq!(hit.len(), 1);
        assert_eq!(hit[0].text, "`AGENTS.md` § Payments (lines 4-5) names `service/payment/**`.");
        assert!(named_sections("AGENTS.md", text, &["web/a.ts".to_string()]).is_empty());
    }
}
