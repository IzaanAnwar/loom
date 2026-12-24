//! Merge bypasses (plan r7 §5, with the review's P5, P6, P11): a push or an API write that would move a protected
//! base of the caller's repo, landing commits there without loom's merge checks (claims, CI, review), is denied
//! before it runs. Each check is a positive match: what loom can't parse goes through and is reported afterwards.
//!
//! Protected: the repo's default branch, the long-lived names merge-when-green keeps, `[merge] protected_branches`
//! from the user's own config (outside the repo, so a PR can't weaken it), and every branch a synced PR merged into
//! lately or an open PR targets, unless it is only an open PR's head with nothing merged into it (a stacked base
//! stays pushable; an integration base does not, P6).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::policy::Authors;
use super::shell;
use crate::config::Config;
use crate::domain::ops::file_claim::reflog::Files;
use crate::domain::ops::yard;

/// Branch names merge-when-green never deletes: long-lived by name.
pub const LONG_LIVED: &[&str] = &["main", "master", "release", "patch-release", "develop"];
const LONG_LIVED_PREFIXES: &[&str] = &["release/", "hotfix/"];

/// `git push` options that take the next word as their value.
const PUSH_VALUED: &[&str] = &["--repo", "-o", "--push-option", "--receive-pack", "--exec"];
/// GraphQL mutations that move a branch.
const GRAPHQL_BRANCH_WRITES: &[&str] = &["createcommitonbranch", "updaterefs", "updateref", "createref"];

/// The branches of a repo synced PRs name, for its protected set.
#[derive(Clone, Debug, Default)]
pub struct Bases {
    /// Bases a PR merged into lately.
    pub merged_into: BTreeSet<String>,
    /// Bases of open PRs.
    pub open_into: BTreeSet<String>,
    /// Heads of open PRs.
    pub open_heads: BTreeSet<String>,
}

/// The repo a command acts on, from the checkout it runs in.
struct Repo {
    slug: String,
    common: PathBuf,
    branch: Option<String>,
}

pub fn deny(cfg: &Config, words: &[String], dir: &str, authors: &dyn Authors) -> Option<String> {
    let (prog, _) = shell::split_program(words)?;
    match prog {
        "git" => git_push(cfg, words, dir, authors),
        "gh" => gh_write(cfg, words, dir, authors),
        "curl" | "wget" | "http" | "https" | "xh" => net_write(cfg, words, dir, authors),
        _ => None,
    }
}

fn denied(slug: &str, dst: &str) -> String {
    format!(
        "Pushing to {dst} lands commits on {slug}'s base without loom's merge checks (claims, CI, review). Push your \
         branch and merge with `loom pr merge {slug}#<n>`."
    )
}

/// The repo of the checkout at `dir`: its `origin` from the config file when that names a repo on this GitHub, else
/// as git reads it (K2: `url.*.insteadOf`, includes).
fn repo_at(cfg: &Config, dir: &Path) -> Option<Repo> {
    let files = Files::of(dir)?;
    let raw = config_values(&files.common).get("remote.origin.url").and_then(|v| v.first().cloned());
    let slug = match raw.as_deref().and_then(|u| slug_of(cfg, u)) {
        Some(slug) => slug,
        None => slug_of(cfg, &git_origin(&files.top)?)?,
    };
    Some(Repo { slug, common: files.common.clone(), branch: files.head().branch })
}

/// `origin`'s URL as git reads it.
fn git_origin(top: &Path) -> Option<String> {
    let io = crate::gh::cmd::GitIo { isolated: true, ..Default::default() };
    let out = crate::gh::cmd::git_with(top, &["remote", "get-url", "origin"], &io).ok()?;
    let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !url.is_empty()).then_some(url)
}

fn slug_of(cfg: &Config, url: &str) -> Option<String> {
    let web = cfg.gh.web();
    let host = web.trim_start_matches("https://").trim_start_matches("http://").to_string();
    crate::domain::ops::file_claim::slug_of_url(url, &host)
}

fn own(cfg: &Config, repo: &Repo, slug: &str) -> bool {
    slug.eq_ignore_ascii_case(&repo.slug)
        || cfg.gh.resolve(slug).is_some() && cfg.gh.resolve(&repo.slug) == cfg.gh.resolve(slug)
}

/// The protected branch names of `repo`, as a test.
fn protected(cfg: &Config, repo: &Repo, authors: &dyn Authors) -> impl Fn(&str) -> bool {
    let default = std::fs::read_to_string(repo.common.join("refs/remotes/origin/HEAD"))
        .ok()
        .and_then(|t| t.trim().strip_prefix("ref: refs/remotes/origin/").map(str::to_string));
    let configured: BTreeSet<String> = cfg
        .merge
        .protected_branches
        .iter()
        .filter(|(k, _)| {
            k.eq_ignore_ascii_case(&repo.slug)
                || cfg.gh.resolve(k) == cfg.gh.resolve(&repo.slug) && cfg.gh.resolve(k).is_some()
        })
        .flat_map(|(_, v)| v.iter().cloned())
        .collect();
    let bases = authors.bases(&repo.slug);
    move |name: &str| {
        default.as_deref() == Some(name)
            || LONG_LIVED.contains(&name)
            || LONG_LIVED_PREFIXES.iter().any(|p| name.starts_with(p))
            || configured.contains(name)
            || bases.merged_into.contains(name)
            || (bases.open_into.contains(name) && !bases.open_heads.contains(name))
    }
}

/// `git [-C dir] [-c k=v]... push [options] [remote [refspec...]]`.
fn git_push(cfg: &Config, words: &[String], dir: &str, authors: &dyn Authors) -> Option<String> {
    let args = shell::program(words).get(1..)?;
    let start = PathBuf::from(dir);
    let mut dir = start.clone();
    let mut overrides: BTreeMap<String, String> = BTreeMap::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-C" => {
                dir = dir.join(args.get(i + 1)?);
                i += 2;
            }
            "-c" => {
                let (k, v) = args.get(i + 1)?.split_once('=').unwrap_or((args[i + 1].as_str(), "true"));
                overrides.insert(k.to_string(), v.to_string());
                i += 2;
            }
            "--git-dir" | "--work-tree" | "--namespace" => i += 2,
            a if a.starts_with('-') => i += 1,
            "push" => break,
            _ => return None,
        }
    }
    let rest = args.get(i + 1..)?;
    // One `git config` for every push (K2): the origin and the pushed remote as git rewrites them (`insteadOf`,
    // `pushInsteadOf`, the command's own `-c`), and the destination config.
    let files = Files::of(&dir)?;
    let config = Config2::read(&files.top, &overrides);
    let mut flags: BTreeSet<&str> = BTreeSet::new();
    let mut positional: Vec<&str> = Vec::new();
    let mut j = 0;
    while j < rest.len() {
        let a = rest[j].as_str();
        if PUSH_VALUED.contains(&a) {
            j += 2;
            continue;
        }
        match a.starts_with('-') && a.len() > 1 {
            true => {
                flags.insert(a);
            }
            false => positional.push(a),
        }
        j += 1;
    }
    // A yard branch stays here whatever the remote, so this comes before the remote is read.
    let branch = files.head().branch;
    let push = Push {
        dir: &start,
        global: &args[..i],
        rest,
        flags: &flags,
        refspecs: positional.get(1..).unwrap_or_default(),
    };
    if let Some(why) = yard_push(&files.top, branch.as_deref(), &push) {
        return Some(why);
    }
    let remote = match positional.first() {
        Some(r) => r.to_string(),
        None => config.remote_for(branch.as_deref()),
    };
    let origin = config
        .first("remote.origin.url")
        .map(|u| config.rewrite(&u, false))
        .or_else(|| config_values(&files.common).get("remote.origin.url").and_then(|v| v.first().cloned()))?;
    let repo = Repo { slug: slug_of(cfg, &origin)?, common: files.common.clone(), branch };
    let own_remote = config.push_urls(&remote).iter().any(|u| slug_of(cfg, u).is_some_and(|s| own(cfg, &repo, &s)));
    if !own_remote {
        return None;
    }
    let is_protected = protected(cfg, &repo, authors);
    if ["--all", "--branches", "--mirror"].iter().any(|f| flags.contains(f)) {
        return Some(format!(
            "`git push --all/--branches/--mirror` pushes every branch, {}'s base among them, without loom's merge \
             checks. Push your own branch: `git push {remote} <branch>`.",
            repo.slug
        ));
    }
    let deleting = flags.contains("-d") || flags.contains("--delete");
    let refspecs = positional.get(1..).unwrap_or_default();
    if refspecs.is_empty() {
        // `--tags` alone pushes tags and moves no branch (K13).
        if flags.contains("--tags") {
            return None;
        }
        return bare(&config, &repo, &remote, &is_protected);
    }
    for spec in refspecs {
        let spec = spec.trim_start_matches('+');
        let (src, dst) = match spec.split_once(':') {
            Some((s, d)) => (s, Some(d.to_string())),
            None => (spec, None),
        };
        // A pattern pushes every branch it matches, the base among them, as `--all` does (K3).
        let target = dst.as_deref().filter(|d| !d.is_empty()).unwrap_or(src);
        if spec.contains('*') {
            if target.starts_with("refs/") && !target.starts_with("refs/heads/") {
                continue;
            }
            return Some(format!(
                "`git push {remote} {spec}` pushes every branch the pattern matches, {}'s base among them, without \
                 loom's merge checks. Push your own branch: `git push {remote} <branch>`.",
                repo.slug
            ));
        }
        let current = |s: &str| match s {
            "HEAD" | "@" => repo.branch.clone(),
            other => Some(other.trim_start_matches("refs/heads/").to_string()),
        };
        let dst = match (dst, deleting) {
            (Some(d), _) if !d.is_empty() => Some(d),
            (_, true) => Some(src.to_string()),
            (Some(_), false) => None,
            (None, false) => match current(src) {
                Some(b) => match config.map(&remote, &b) {
                    Some(d) => Some(d),
                    None => {
                        return Some(format!(
                            "loom can't read this checkout's push config, so it can't tell where `git push {remote} \
                             {b}` lands. Name the destination: `git push {remote} {b}:<branch>`."
                        ));
                    }
                },
                None => None,
            },
        };
        let Some(dst) = dst else { continue };
        let dst = match dst.as_str() {
            "HEAD" | "@" => match &repo.branch {
                Some(b) => b.clone(),
                None => continue,
            },
            d => d.to_string(),
        };
        if dst.starts_with("refs/") && !dst.starts_with("refs/heads/") {
            continue;
        }
        let name = dst.trim_start_matches("refs/heads/");
        if is_protected(name) {
            return Some(denied(&repo.slug, name));
        }
    }
    None
}

/// One `git push` as typed: where it runs, git's own options before `push`, and what follows it.
struct Push<'a> {
    dir: &'a Path,
    global: &'a [String],
    rest: &'a [String],
    flags: &'a BTreeSet<&'a str>,
    refspecs: &'a [&'a str],
}

/// A push that would carry yard work anywhere, to any remote: yard work stays on this machine. The words give the
/// early answer; the refs git itself would write (`push --dry-run --porcelain`) decide, so no spelling, pattern or
/// configured refspec gets past it.
fn yard_push(top: &Path, branch: Option<&str>, push: &Push) -> Option<String> {
    if push.flags.contains("--no-verify") {
        return Some(
            "`git push --no-verify` skips the repo's pre-push checks, loom's yard fence among them: push without it."
                .into(),
        );
    }
    if !has_yard(top) {
        return None;
    }
    if let Some(why) = yard_words(branch, push) {
        return Some(why);
    }
    match dry_run(push) {
        Ok(refs) => refs.iter().find_map(|(from, to)| yard_ref(top, from, to)),
        Err(why) => Some(format!(
            "this repo has yard branches, and loom can't tell which refs this push writes ({why}). Push one named \
             branch: `git push <remote> <branch>`."
        )),
    }
}

/// Whether the repo has any yard branch.
fn has_yard(top: &Path) -> bool {
    let io = crate::gh::cmd::GitIo { isolated: true, ..Default::default() };
    let args = ["for-each-ref", "--count=1", "--format=%(refname)", "refs/heads/yard/"];
    crate::gh::cmd::git_with(top, &args, &io).is_ok_and(|o| !o.stdout.trim_ascii().is_empty())
}

/// The early answer from the words alone: a yard branch named, pushed as the current branch, or every branch.
fn yard_words(branch: Option<&str>, push: &Push) -> Option<String> {
    let current = branch.filter(|b| yard::is_yard(b));
    if ["--all", "--branches", "--mirror"].iter().any(|f| push.flags.contains(f)) {
        return Some(yard::local_only("this repo's yard branches", "be pushed"));
    }
    if push.refspecs.is_empty() {
        return current.filter(|_| !push.flags.contains("--tags")).map(|b| yard::local_only(b, "be pushed"));
    }
    for spec in push.refspecs {
        let spec = spec.trim_start_matches('+');
        let (src, dst) = spec.split_once(':').unwrap_or((spec, ""));
        let src = match src {
            "HEAD" | "@" => branch.unwrap_or(""),
            other => other,
        };
        if let Some(b) = [src, dst].into_iter().find(|b| yard::is_yard(b)) {
            return Some(yard::local_only(b.trim_start_matches("refs/heads/"), "be pushed"));
        }
    }
    None
}

/// The `(local ref, remote ref)` pairs the push would write, as git resolves them.
fn dry_run(push: &Push) -> std::result::Result<Vec<(String, String)>, String> {
    let mut args: Vec<&str> = push.global.iter().map(String::as_str).collect();
    // The pre-push hook is skipped here: this run only asks git which refs it would write.
    args.extend(["push", "--dry-run", "--porcelain", "--no-verify"]);
    args.extend(push.rest.iter().map(String::as_str).filter(|a| !matches!(*a, "--dry-run" | "-n" | "--porcelain" | "--no-verify")));
    let io = crate::gh::cmd::GitIo { isolated: true, ..Default::default() };
    let out = crate::gh::cmd::git_with(push.dir, &args, &io).map_err(|e| e.to_string())?;
    let refs: Vec<(String, String)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut parts = l.split('\t');
            let flag = parts.next()?;
            let (from, to) = parts.next()?.split_once(':')?;
            (flag.chars().count() == 1).then(|| (from.to_string(), to.to_string()))
        })
        .collect();
    if refs.is_empty() && !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(err.lines().find(|l| !l.trim().is_empty()).unwrap_or("git push --dry-run failed").to_string());
    }
    Ok(refs)
}

/// Why one ref the push writes is yard work: a yard branch on either side, or a tag on commits only yard
/// branches hold.
fn yard_ref(top: &Path, from: &str, to: &str) -> Option<String> {
    if let Some(b) = [from, to].into_iter().find(|r| r.starts_with("refs/heads/yard/")) {
        return Some(yard::local_only(b.trim_start_matches("refs/heads/"), "be pushed"));
    }
    let tag = to.strip_prefix("refs/tags/")?;
    let io = crate::gh::cmd::GitIo { isolated: true, ..Default::default() };
    let peel = format!("{from}^{{commit}}");
    let commit = crate::gh::cmd::git_with(top, &["rev-parse", "--verify", "--quiet", &peel], &io).ok()?;
    let commit = String::from_utf8_lossy(&commit.stdout).trim().to_string();
    if commit.is_empty() {
        return None;
    }
    let args = ["for-each-ref", "--contains", &commit, "--format=%(refname)", "refs/heads", "refs/remotes"];
    let holders = crate::gh::cmd::git_with(top, &args, &io).ok()?;
    let holders = String::from_utf8_lossy(&holders.stdout).to_string();
    let mut holders = holders.lines().filter(|l| !l.is_empty()).peekable();
    holders.peek()?;
    holders.all(|h| h.starts_with("refs/heads/yard/")).then(|| {
        format!(
            "tag {tag} points at commits only yard branches hold: yard work stays on this machine, so loom never \
                 lets it be pushed, tagged or released. To keep the idea, an owner's item takes it on (`loom yard \
                 promote <plot> --work <item>`) on a normal branch."
        )
    })
}

/// A bare `git push` or `git push <remote>`, decided from config (R10, P5).
fn bare(config: &Config2, repo: &Repo, remote: &str, is_protected: &impl Fn(&str) -> bool) -> Option<String> {
    if !config.readable {
        return Some(format!(
            "loom can't read this checkout's push config, so it can't tell where a bare `git push` lands. Name the \
             branch: `git push {remote} <branch>`."
        ));
    }
    let mode = config.get("push.default").unwrap_or_else(|| "simple".into()).to_ascii_lowercase();
    if config.get(&format!("remote.{remote}.push")).is_some() || mode == "matching" {
        return Some(format!(
            "A bare push here pushes by config (`remote.{remote}.push` or `push.default=matching`), which can move \
             {}'s base. Name the branch: `git push {remote} <branch>`.",
            repo.slug
        ));
    }
    let Some(branch) = &repo.branch else { return None };
    let upstream =
        config.get(&format!("branch.{branch}.merge")).map(|m| m.trim_start_matches("refs/heads/").to_string());
    let dst = match mode.as_str() {
        "nothing" => return None,
        "current" => branch.clone(),
        _ => upstream.unwrap_or_else(|| branch.clone()),
    };
    is_protected(&dst).then(|| denied(&repo.slug, &dst))
}

/// The push config of a checkout: one `git config --get-regexp` (includes read), under the command's own `-c`.
struct Config2 {
    /// Every value of each key, in git's order (`norm_key`).
    values: BTreeMap<String, Vec<String>>,
    /// `url.<base>.insteadOf` and `pushInsteadOf`: (base, prefix, push only).
    rewrites: Vec<(String, String, bool)>,
    readable: bool,
}

/// A key as git prints it: the section and the variable lowercased, a subsection (a remote's, a branch's, a URL)
/// kept as written.
fn norm_key(k: &str) -> String {
    match (k.find('.'), k.rfind('.')) {
        (Some(a), Some(b)) if a < b => {
            format!("{}{}{}", k[..a].to_ascii_lowercase(), &k[a..b], k[b..].to_ascii_lowercase())
        }
        _ => k.to_ascii_lowercase(),
    }
}

impl Config2 {
    fn read(top: &Path, overrides: &BTreeMap<String, String>) -> Config2 {
        let pattern = r"^(push\.default|remote\.pushdefault|remote\..*\.(push|url|pushurl)|branch\..*\.(remote|pushremote|merge)|url\..*\.(insteadof|pushinsteadof))$";
        let out = Command::new("git")
            .arg("-C")
            .arg(top)
            .args(["config", "--get-regexp", pattern])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        let (text, readable) = match out {
            Ok(o) if o.status.success() => (String::from_utf8_lossy(&o.stdout).into_owned(), true),
            Ok(o) if o.status.code() == Some(1) => (String::new(), true),
            _ => (String::new(), false),
        };
        let mut values: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for line in text.lines() {
            let (k, v) = line.split_once(' ').unwrap_or((line, ""));
            values.entry(norm_key(k)).or_default().push(v.to_string());
        }
        // The command's own `-c` replaces what config says for that key; a URL rewrite is one more.
        for (k, v) in overrides {
            let k = norm_key(k);
            match k.starts_with("url.") {
                true => values.entry(k).or_default().push(v.clone()),
                false => {
                    values.insert(k, vec![v.clone()]);
                }
            }
        }
        let mut rewrites = Vec::new();
        for (k, list) in &values {
            let Some(rest) = k.strip_prefix("url.") else { continue };
            let (base, push) = match (rest.strip_suffix(".pushinsteadof"), rest.strip_suffix(".insteadof")) {
                (Some(b), _) => (b, true),
                (None, Some(b)) => (b, false),
                _ => continue,
            };
            rewrites.extend(list.iter().map(|prefix| (base.to_string(), prefix.clone(), push)));
        }
        Config2 { values, rewrites, readable }
    }

    fn get(&self, key: &str) -> Option<String> {
        self.values.get(&norm_key(key)).and_then(|v| v.last().cloned())
    }

    fn first(&self, key: &str) -> Option<String> {
        self.values.get(&norm_key(key)).and_then(|v| v.first().cloned())
    }

    fn all(&self, key: &str) -> &[String] {
        self.values.get(&norm_key(key)).map_or(&[], Vec::as_slice)
    }

    /// `url` as git rewrites it: the longest matching `pushInsteadOf` prefix for a push, else the longest
    /// `insteadOf`.
    fn rewrite(&self, url: &str, push: bool) -> String {
        let best = |push_only: bool| {
            self.rewrites
                .iter()
                .filter(|(_, prefix, p)| *p == push_only && !prefix.is_empty() && url.starts_with(prefix.as_str()))
                .max_by_key(|(_, prefix, _)| prefix.len())
        };
        let found = match push {
            true => best(true).or_else(|| best(false)),
            false => best(false),
        };
        match found {
            Some((base, prefix, _)) => format!("{base}{}", &url[prefix.len()..]),
            None => url.to_string(),
        }
    }

    /// Where a push to `remote` (a name or a URL) goes, as git rewrites it: a remote's `pushurl`s (with `insteadOf`),
    /// else its `url`s (with `pushInsteadOf`, else `insteadOf`).
    fn push_urls(&self, remote: &str) -> Vec<String> {
        if remote.contains('/') || remote.contains(':') {
            return vec![self.rewrite(remote, true)];
        }
        let pushurls = self.all(&format!("remote.{remote}.pushurl"));
        if !pushurls.is_empty() {
            return pushurls.iter().map(|u| self.rewrite(u, false)).collect();
        }
        self.all(&format!("remote.{remote}.url")).iter().map(|u| self.rewrite(u, true)).collect()
    }

    /// The remote a bare push goes to.
    fn remote_for(&self, branch: Option<&str>) -> String {
        branch
            .and_then(|b| self.get(&format!("branch.{b}.pushremote")))
            .or_else(|| self.get("remote.pushdefault"))
            .or_else(|| branch.and_then(|b| self.get(&format!("branch.{b}.remote"))))
            .unwrap_or_else(|| "origin".into())
    }

    /// Where `git push <remote> <branch>` lands (git's `map_refspec`): `remote.<r>.push`'s mapping of it, else its
    /// upstream under `push.default=upstream`, else the same name. `None` when the config can't be read.
    fn map(&self, remote: &str, branch: &str) -> Option<String> {
        if !self.readable {
            return None;
        }
        let full = format!("refs/heads/{branch}");
        for spec in self.all(&format!("remote.{remote}.push")) {
            let spec = spec.trim_start_matches('+');
            let Some((s, d)) = spec.split_once(':') else { continue };
            if s == full || s == branch {
                return Some(d.to_string());
            }
            if let (Some((sp, ss)), Some((dp, ds))) = (s.split_once('*'), d.split_once('*'))
                && let Some(mid) = full.strip_prefix(sp).and_then(|r| r.strip_suffix(ss))
            {
                return Some(format!("{dp}{mid}{ds}"));
            }
        }
        let mode = self.get("push.default").unwrap_or_default().to_ascii_lowercase();
        if mode == "upstream"
            && let Some(m) = self.get(&format!("branch.{branch}.merge"))
        {
            return Some(m);
        }
        Some(branch.to_string())
    }
}

/// A repo's config file, read as `section.sub.key` → values (lowercased section and key).
fn config_values(common: &Path) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let Ok(text) = std::fs::read_to_string(common.join("config")) else { return out };
    let mut section = String::new();
    for line in text.lines() {
        let l = line.trim();
        if let Some(head) = l.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
            section = match head.split_once(' ') {
                Some((s, sub)) => format!("{}.{}", s.to_ascii_lowercase(), sub.trim().trim_matches('"')),
                None => head.to_ascii_lowercase(),
            };
            continue;
        }
        if let Some((k, v)) = l.split_once('=') {
            out.entry(format!("{section}.{}", k.trim().to_ascii_lowercase())).or_default().push(v.trim().to_string());
        }
    }
    out
}

/// `gh api` writes that move a branch of the caller's repo (P11: `shell::gh_api`'s own `writes`), `gh repo sync
/// <repo>` (it moves a branch on GitHub), and GraphQL mutations that write a branch.
fn gh_write(cfg: &Config, words: &[String], dir: &str, authors: &dyn Authors) -> Option<String> {
    let repo = repo_at(cfg, Path::new(dir))?;
    let is_protected = protected(cfg, &repo, authors);
    if let Some(("sync", args)) = shell::gh_sub(words, "repo")
        && let Some(target) = args.iter().find(|a| !a.starts_with('-'))
        && own(cfg, &repo, target)
    {
        let branch = flag_value(&args, &["-b", "--branch"]).unwrap_or_else(|| "its default branch".into());
        return Some(format!(
            "`gh repo sync {target}` moves {branch} on GitHub without loom's merge checks. Sync your local branch \
             (`gh repo sync` with no repo, or `git pull`) and merge through `loom pr merge`."
        ));
    }
    let api = shell::gh_api(words)?;
    if api.path == "graphql" {
        let lower: Vec<String> = words.iter().map(|w| w.to_ascii_lowercase()).collect();
        let hit = lower.iter().any(|w| GRAPHQL_BRANCH_WRITES.iter().any(|m| w.contains(m)));
        return hit.then(|| {
            "That GraphQL mutation writes a branch on GitHub without loom's merge checks. Push your branch and merge \
             with `loom pr merge <owner/repo>#<n>`."
                .to_string()
        });
    }
    if !api.writes {
        return None;
    }
    let args = shell::program(words);
    let field = |name: &str| {
        args.windows(2).find_map(|w| {
            let flag = matches!(w[0].as_str(), "-f" | "-F" | "--field" | "--raw-field");
            w[1].strip_prefix(&format!("{name}=")).filter(|_| flag).map(str::to_string)
        })
    };
    api_target(cfg, &repo, &api.path, field("branch"), field("ref"), &is_protected)
}

/// The branch an API write to `path` moves, when it is protected.
fn api_target(
    cfg: &Config,
    repo: &Repo,
    path: &str,
    branch: Option<String>,
    reference: Option<String>,
    is_protected: &impl Fn(&str) -> bool,
) -> Option<String> {
    let path = path.split(['?', '#']).next().unwrap_or(path).trim_matches('/');
    let segs: Vec<&str> = path.split('/').collect();
    let ["repos", owner, name, rest @ ..] = segs.as_slice() else { return None };
    let slug = format!("{owner}/{name}");
    if !own(cfg, repo, &slug) {
        return None;
    }
    let target = match rest {
        ["git", "refs", "heads", b @ ..] if !b.is_empty() => Some(b.join("/")),
        ["git", "refs"] => reference.map(|r| r.trim_start_matches("refs/heads/").to_string()),
        ["contents", ..] => Some(branch.unwrap_or_else(|| default_branch(repo))),
        ["merge-upstream"] | ["merges"] => Some(branch.unwrap_or_else(|| default_branch(repo))),
        _ => None,
    }?;
    is_protected(&target).then(|| denied(&slug, &target))
}

fn default_branch(repo: &Repo) -> String {
    std::fs::read_to_string(repo.common.join("refs/remotes/origin/HEAD"))
        .ok()
        .and_then(|t| t.trim().strip_prefix("ref: refs/remotes/origin/").map(str::to_string))
        .unwrap_or_else(|| "main".into())
}

/// curl, wget and httpie writes to the GitHub API that move a branch.
fn net_write(cfg: &Config, words: &[String], dir: &str, authors: &dyn Authors) -> Option<String> {
    let args = shell::program(words).get(1..)?;
    let api = cfg.gh.web().replace("https://", "https://api.");
    let url = args.iter().find(|a| a.starts_with(&api) || a.starts_with("https://api.github.com"))?;
    let method = flag_value(args, &["-X", "--request", "--method"]).map(|m| m.to_ascii_uppercase());
    let data = args.iter().any(|a| {
        matches!(
            a.as_str(),
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--json" | "--post-data" | "--body-data"
        ) || a.starts_with("--data")
    });
    let writes = method.as_deref().map_or(data, |m| m != "GET" && m != "HEAD");
    if !writes {
        return None;
    }
    let repo = repo_at(cfg, Path::new(dir))?;
    let is_protected = protected(cfg, &repo, authors);
    let path = url.split_once("://").map_or(url.as_str(), |(_, r)| r.split_once('/').map_or("", |(_, p)| p));
    if path.trim_matches('/') == "graphql" {
        let lower: Vec<String> = args.iter().map(|w| w.to_ascii_lowercase()).collect();
        let hit = lower.iter().any(|w| GRAPHQL_BRANCH_WRITES.iter().any(|m| w.contains(m)));
        return hit.then(|| "That GraphQL mutation writes a branch on GitHub without loom's merge checks.".into());
    }
    // A body loom doesn't parse: a write to a branch path is judged on the path alone, an unnamed branch as the default.
    api_target(cfg, &repo, path, None, None, &is_protected)
}

fn flag_value(args: &[String], names: &[&str]) -> Option<String> {
    args.iter().enumerate().find_map(|(i, a)| {
        names.iter().find_map(|n| match a.strip_prefix(n) {
            Some("") => args.get(i + 1).cloned(),
            Some(v) => v.strip_prefix('=').map(str::to_string).or_else(|| (n.len() == 2).then(|| v.to_string())),
            None => None,
        })
    })
}
