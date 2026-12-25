//! The GitHub evidence plane. `sync` snapshots PRs into `pr` and emits their lifecycle events,
//! `gate` opens the policy gates, `release` reads shipped work from local clones.

pub mod api;
pub mod ci;
pub mod client;
pub mod cmd;
pub mod glob;
pub mod heads;
pub mod host;
pub mod jira_note;
pub mod lineage;
pub mod link;
pub mod mirror;
pub mod node;
pub mod orgs;
pub mod pipeline;
pub mod prod_tag;
pub mod prs;
pub mod pushed;
pub mod release;
pub mod renames;
pub mod required;
pub mod snapshot;
pub mod sync;
pub mod thread;
pub mod writeback;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::clock::Ts;
use crate::domain::model::Pr;
use crate::error::{Error, Result};

/// `[gh]` in loom.toml.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct GhConfig {
    #[serde(default)]
    pub owner: String,
    /// Release key (`release record --tag key=tag`) to a bare repo name or `owner/name`.
    #[serde(default)]
    pub repos: BTreeMap<String, String>,
    /// The directory holding the local clones (`<clones>/<repo>`); a leading `~` is the home directory.
    pub clones: Option<String>,
    /// Clone directory names that differ from the repo name.
    #[serde(default)]
    pub clone_dirs: BTreeMap<String, String>,
    /// Prefixes a repo's short name drops, stripped in this order (`["acme-"]`: `acme-billing` is `billing`).
    #[serde(default)]
    pub name_prefixes: Vec<String>,
    /// The GitHub host; empty is github.com, else a GitHub Enterprise Server host.
    #[serde(default)]
    pub host: String,
    /// The client id of the OAuth app `loom github connect` signs in with (device flow; no secret).
    #[serde(default)]
    pub client_id: String,
    /// The proxy and certificate variables (`HTTPS_PROXY`, `NO_PROXY`, `SSL_CERT_FILE`, …) the merge gate's git fetches
    /// use when they send loom's own GitHub sign-in (`heads`); the caller's environment is never taken then.
    #[serde(default)]
    pub git_env: BTreeMap<String, String>,
    /// Where the merge gate fetches a PR's commits instead of GitHub (`heads`): only in a `test-fault` build, for
    /// tests; never read from loom.toml.
    #[serde(skip)]
    pub git_remote: Option<String>,
}

impl GhConfig {
    /// The local repo name from a bare or qualified config entry.
    pub fn repo_name(entry: &str) -> &str {
        entry.split_once('/').map_or(entry, |(_, name)| name)
    }

    /// A GitHub slug from a repo entry, using the default owner for a bare name.
    pub fn repo_full(&self, entry: &str) -> Result<String> {
        let (owner, name) = entry.split_once('/').unwrap_or((&self.owner, entry));
        if !is_slug(owner) || !is_slug(name) {
            return Err(Error::usage(format!(
                "invalid GitHub repo {entry:?} in loom.toml: use owner/name or set [gh] owner for a bare name"
            )));
        }
        Ok(format!("{owner}/{name}"))
    }

    /// The GitHub slug of the entry whose repo name is `name` (a clone directory's name, never a key).
    pub fn full_for_name(&self, name: &str) -> Option<String> {
        self.repos.values().find(|entry| Self::repo_name(entry) == name).and_then(|entry| self.repo_full(entry).ok())
    }

    /// Refuses two entries with the same repo name under different owners: clones, short ids and KPIs are keyed
    /// by the bare name, so they would mix the two repos.
    pub fn validate(&self) -> Result<()> {
        if !self.host.trim().is_empty() {
            api::Endpoints::for_host(&self.host).map_err(Error::usage)?;
        }
        let mut seen: BTreeMap<String, String> = BTreeMap::new();
        for entry in self.repos.values() {
            let Ok(full) = self.repo_full(entry) else { continue };
            let name = Self::repo_name(entry).to_ascii_lowercase();
            match seen.get(&name) {
                Some(other) if !other.eq_ignore_ascii_case(&full) => {
                    return Err(Error::usage(format!(
                        "loom.toml [gh.repos] has two repos named {name:?} ({other} and {full}): give one a distinct name"
                    )));
                }
                _ => {
                    seen.insert(name, full);
                }
            }
        }
        // A key that is another entry's repo name makes "name or key" lookups (paths, search, `repo#n`) ambiguous.
        let same_repo = |a: &str, b: &str| match (self.repo_full(a), self.repo_full(b)) {
            (Ok(a), Ok(b)) => a.eq_ignore_ascii_case(&b),
            _ => Self::repo_name(a).eq_ignore_ascii_case(Self::repo_name(b)),
        };
        for (key, entry) in &self.repos {
            if let Some((other, _)) = self.repos.iter().find(|(k, e)| {
                *k != key && Self::repo_name(e).eq_ignore_ascii_case(key) && !same_repo(e, entry)
            }) {
                return Err(Error::usage(format!(
                    "loom.toml [gh.repos] key {key:?} is also the repo name of {other:?}: rename the key"
                )));
            }
        }
        Ok(())
    }

    /// The keys a config change renamed, as (old, new): a key gone from `before` whose repo `self` still
    /// names under another key (a key new to the config first).
    pub fn renamed_keys(&self, before: &GhConfig) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for (old, entry) in &before.repos {
            if self.repos.contains_key(old) {
                continue;
            }
            let Ok(full) = before.repo_full(entry) else { continue };
            let mut keys: Vec<&String> = self
                .repos
                .iter()
                .filter(|(_, e)| self.repo_full(e).is_ok_and(|f| f.eq_ignore_ascii_case(&full)))
                .map(|(k, _)| k)
                .collect();
            keys.sort_by_key(|k| before.repos.contains_key(k.as_str()));
            if let Some(new) = keys.first() {
                out.push((old.clone(), (*new).clone()));
            }
        }
        out
    }

    /// The distinct GitHub repositories configured for sync.
    pub fn full_repos(&self) -> Result<Vec<String>> {
        let mut repos = self.repos.values().map(|entry| self.repo_full(entry)).collect::<Result<Vec<_>>>()?;
        repos.sort_unstable();
        repos.dedup();
        Ok(repos)
    }

    /// The configured repo key from a PR URL on this GitHub.
    pub fn repo_key_for_pr_url(&self, url: &str) -> Option<String> {
        let (owner, name, _) = self.own_pr(url).ok()?;
        self.resolve(&format!("{owner}/{name}")).map(|(key, _)| key)
    }

    /// Where this GitHub's web pages are (`https://github.com` or `https://<[gh] host>`): every PR and issue URL loom
    /// builds or reads for it starts here.
    pub fn web(&self) -> String {
        web_base(&self.host)
    }

    /// `owner`, `name` and number of a PR URL on this GitHub; a PR on another host is refused.
    pub fn own_pr(&self, url: &str) -> Result<(String, String, i64)> {
        let web = self.web();
        if !url.get(..web.len()).is_some_and(|p| p.eq_ignore_ascii_case(&web)) || !url[web.len()..].starts_with('/') {
            return Err(Error::usage(format!("not a PR on {web}: {url}")));
        }
        parse_pr_url(url)
    }

    pub fn repo_names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.repos.values().map(|entry| Self::repo_name(entry)).collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    /// The release key and bare repo name for a key, a bare name or a configured GitHub slug.
    pub fn resolve(&self, key_or_name: &str) -> Option<(String, String)> {
        if key_or_name.contains('/') {
            return self
                .repos
                .iter()
                .find(|(_, entry)| self.repo_full(entry).is_ok_and(|full| full.eq_ignore_ascii_case(key_or_name)))
                .map(|(k, entry)| (k.clone(), Self::repo_name(entry).to_string()));
        }
        if let Some(name) = self.repos.get(key_or_name) {
            return Some((key_or_name.to_string(), Self::repo_name(name).to_string()));
        }
        self.repos
            .iter()
            .map(|(k, entry)| (k, Self::repo_name(entry)))
            .find(|(_, n)| *n == key_or_name)
            .map(|(k, n)| (k.clone(), n.to_string()))
    }

    /// The release key and repo name for a key, a repo name, or its short name (`billing`): how people name a
    /// service.
    pub fn resolve_service(&self, s: &str) -> Option<(String, String)> {
        self.resolve(s).or_else(|| {
            self.repos
                .iter()
                .map(|(k, entry)| (k, Self::repo_name(entry)))
                .find(|(_, n)| self.short_names(n).contains(&s))
                .map(|(k, n)| (k.clone(), n.to_string()))
        })
    }

    /// The repo name after each `name_prefixes` strip in turn (`acme-pki-docs`: `pki-docs`, `docs`).
    fn short_names<'a>(&self, name: &'a str) -> Vec<&'a str> {
        let mut out = Vec::new();
        let mut n = name;
        for p in self.name_prefixes.iter().filter(|p| !p.is_empty()) {
            if let Some(rest) = n.strip_prefix(p.as_str()) {
                n = rest;
                out.push(n);
            }
        }
        out
    }

    /// The repo name without its `name_prefixes`.
    pub fn short_name<'a>(&self, name: &'a str) -> &'a str {
        self.name_prefixes
            .iter()
            .fold(name, |n, p| if p.is_empty() { n } else { n.strip_prefix(p.as_str()).unwrap_or(n) })
    }

    /// A PR's URL from its URL, `owner/name#N`, or a `[gh.repos]` key or repo name with `#N` (`app#522`).
    pub fn pr_url(&self, spec: &str) -> Result<String> {
        let spec = spec.trim();
        if spec.starts_with("https://") {
            let (owner, name, n) = self.own_pr(spec)?;
            return Ok(format!("{}/{owner}/{name}/pull/{n}", self.web()));
        }
        let bad = || {
            Error::usage(format!(
                "not a PR: {spec:?}; use its URL, owner/name#N, or a [gh.repos] key or repo name with #N (app#522)"
            ))
        };
        let (repo, n) = spec.rsplit_once('#').ok_or_else(bad)?;
        let n: i64 = n.parse().ok().filter(|n| *n > 0).ok_or_else(bad)?;
        let full = if repo.contains('/') {
            self.repo_full(repo).map_err(|_| bad())?
        } else {
            let (key, _) = self.resolve_service(repo).ok_or_else(|| {
                Error::usage(format!(
                    "no repo {repo:?} in loom.toml [gh.repos]: name the PR by its URL or owner/name#N, which need no \
                     config"
                ))
            })?;
            self.repo_full(&self.repos[&key])?
        };
        Ok(format!("{}/{full}/pull/{n}", self.web()))
    }

    /// The configured repo a directory is in: a clone under `clones`, a git worktree of one (its `.git` file
    /// names the clone), or a worktree named after the repo's key or short name (`landing-87-banner`).
    pub fn repo_for_path(&self, path: &str) -> Option<String> {
        let path = Path::new(path.trim_end_matches('/'));
        let names = self.repo_names();
        for name in &names {
            // A checkout's path may come canonical (`/private/var/...` for `/var/...` on macOS): either form of the
            // clones directory names it.
            if let Ok(dir) = self.clone_dir(name)
                && (path.starts_with(&dir) || dir.canonicalize().is_ok_and(|d| path.starts_with(d)))
            {
                return Some(name.to_string());
            }
        }
        let parts: Vec<&str> = path.iter().filter_map(|p| p.to_str()).collect();
        let at = parts.iter().position(|p| *p == ".worktrees")?;
        let wt = *parts.get(at + 1)?;
        let root: PathBuf = parts[..at + 2].iter().collect();
        if let Ok(text) = std::fs::read_to_string(root.join(".git"))
            && let Some(gitdir) = text.trim().strip_prefix("gitdir:")
        {
            let clone = Path::new(gitdir.trim()).ancestors().find(|a| a.file_name().is_some_and(|f| f == ".git"));
            let dir = clone.and_then(|c| c.parent()).and_then(|p| p.file_name()).and_then(|f| f.to_str());
            if let Some(dir) = dir
                && let Some(name) =
                    names.iter().find(|n| self.clone_dirs.get(**n).map(String::as_str).unwrap_or(n) == dir)
            {
                return Some(name.to_string());
            }
        }
        let mut prefixes: Vec<(String, &str)> = Vec::new();
        for (key, entry) in &self.repos {
            let name = Self::repo_name(entry);
            prefixes.extend([(key.clone(), name), (self.short_name(name).to_string(), name)]);
        }
        prefixes.sort_by_key(|(p, _)| std::cmp::Reverse(p.len()));
        prefixes.into_iter().find(|(p, _)| wt == p || wt.starts_with(&format!("{p}-"))).map(|(_, n)| n.to_string())
    }

    /// The clone of repo `repo` (its name): the one `clone_dirs` names (an absolute path stands alone, else under
    /// `clones`), else `<clones>/<repo>`.
    pub fn clone_dir(&self, repo: &str) -> Result<PathBuf> {
        let configured = self.clone_dirs.get(repo);
        if let Some(dir) = configured.filter(|d| Path::new(d).is_absolute()) {
            return Ok(PathBuf::from(dir));
        }
        Ok(self.clones_base()?.join(configured.map(String::as_str).unwrap_or(repo)))
    }

    fn clones_base(&self) -> Result<PathBuf> {
        let base = self.clones.as_deref().ok_or_else(|| Error::usage("loom.toml has no [gh] clones directory"))?;
        Ok(match base.strip_prefix("~/") {
            Some(rest) => {
                PathBuf::from(std::env::var_os("HOME").ok_or_else(|| Error::internal("HOME is not set"))?).join(rest)
            }
            None => PathBuf::from(base),
        })
    }
}

/// `sync gh --json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncReport {
    pub at: Ts,
    /// True when `--if-stale` found a sync newer than its limit and nothing was fetched.
    pub skipped: bool,
    pub repos: Vec<String>,
    pub prs_seen: u32,
    pub events: u32,
    pub open_own: u32,
    /// Other authors' open PRs: shown read-only.
    pub open_team: u32,
    pub awaiting_owner: u32,
    pub awaiting_team: u32,
    /// Open PRs that would wait on the owner but were idle past `review.stale_days`.
    pub stale: u32,
    /// `--pr`: the PR as stored, with whether the self actor wrote it.
    pub pr: Option<SyncedPr>,
    /// `--pr` on a PR merged on local proof: the proof its merge gate passed on, for the head that merged
    /// (`local_proof::authorized`), so the merge script can say on the PR which checks ran where, even on a re-run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_on_local_proof: Option<crate::domain::ops::local_proof::LocalProof>,
    /// Repos GitHub could not read; the others were still synced.
    pub errors: Vec<String>,
    /// How the whole sync read GitHub's PRs; none for `--pr`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<PrRead>,
}

/// How the whole sync read the PRs: a light list of each repo, then in full only the PRs that need it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrRead {
    /// PRs the lists named.
    pub listed: u32,
    /// PRs read in full.
    pub detailed: u32,
    /// GraphQL calls made.
    pub calls: u32,
    /// GitHub rate-limit points they cost.
    pub cost: u32,
    /// Points left after the last call, and when the limit resets.
    pub remaining: Option<u32>,
    pub reset_at: Option<Ts>,
    /// Where the read changed course: a call GitHub refused as too big and read again smaller, a rate limit
    /// running low, the call cap.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// Why the read stopped: a spent rate limit, a sign-in problem, a failed call.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncedPr {
    #[serde(flatten)]
    pub pr: Pr,
    pub own: bool,
}

/// GitHub's id for the repo `full` (`owner/name`), asked of GitHub itself: for a repo loom synced no PR of yet.
pub fn repo_id(full: &str) -> crate::error::Result<i64> {
    host::current().repo_id(full, std::time::Duration::from_secs(30)).map_err(|e| {
        crate::error::Error::usage(format!(
            "GitHub gave loom no id for {full} ({e}): check the name, and that `gh auth status` is signed in"
        ))
    })
}

/// The web base of a GitHub host as `[gh] host` names it (empty: github.com).
pub fn web_base(host: &str) -> String {
    api::Endpoints::for_host(host).map(|e| e.web).unwrap_or_else(|_| "https://github.com".into())
}

/// `owner/name` and number from `https://<host>/owner/name/pull/N`, on github.com or a GitHub Enterprise Server
/// (`GhConfig::own_pr` also checks the host is the configured one).
pub fn parse_pr_url(url: &str) -> Result<(String, String, i64)> {
    let bad = || Error::usage(format!("not a GitHub PR URL: {url}"));
    let rest = url.strip_prefix("https://").ok_or_else(bad)?;
    let parts: Vec<&str> = rest.trim_end_matches('/').split('/').collect();
    match parts.as_slice() {
        [host, owner, name, "pull", n]
            if !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
                && is_slug(owner) && is_slug(name) =>
        {
            Ok((owner.to_string(), name.to_string(), n.parse().map_err(|_| bad())?))
        }
        _ => Err(bad()),
    }
}

/// GitHub owner and repo names; also what keeps config values out of the GraphQL text.
pub fn is_slug(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// The `ext_ref` of a GitHub issue imported as work (`ext_source = github`), as `import gh-issues` writes it.
pub fn issue_ref(repo_full: &str, number: i64) -> String {
    format!("{repo_full}#{number}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_full_uses_default_or_explicit_owner() {
        let mut cfg = GhConfig { owner: "acme".into(), ..Default::default() };
        assert_eq!(cfg.repo_full("app").unwrap(), "acme/app");
        assert_eq!(cfg.repo_full("otherowner/loom").unwrap(), "otherowner/loom");
        assert!(cfg.repo_full("otherowner/loom/extra").is_err());
        cfg.owner.clear();
        assert_eq!(cfg.repo_full("otherowner/loom").unwrap(), "otherowner/loom");
        assert!(cfg.repo_full("app").is_err());
    }

    #[test]
    fn pr_url_matches_only_its_configured_owner_and_repo() {
        let mut cfg = GhConfig { owner: "acme".into(), ..Default::default() };
        cfg.repos.insert("app".into(), "acme-app".into());
        cfg.repos.insert("desktop".into(), "otherowner/loom".into());
        for (repo, expected) in
            [("acme/acme-app", Some("app")), ("OtherOwner/LOOM", Some("desktop")), ("unknown/loom", None)]
        {
            let url = format!("https://github.com/{repo}/pull/7");
            assert_eq!(cfg.repo_key_for_pr_url(&url).as_deref(), expected, "{url}");
        }
        assert_eq!(cfg.pr_url("desktop#7").unwrap(), "https://github.com/otherowner/loom/pull/7");
    }

    #[test]
    fn the_same_repo_name_under_two_owners_is_refused() {
        let mut cfg = GhConfig { owner: "acme".into(), ..Default::default() };
        cfg.repos.insert("app".into(), "loom".into());
        cfg.repos.insert("again".into(), "acme/loom".into());
        assert!(cfg.validate().is_ok(), "the same repo twice is fine");
        cfg.repos.insert("desktop".into(), "otherowner/loom".into());
        assert!(cfg.validate().unwrap_err().to_string().contains("two repos named \"loom\""));
    }

    #[test]
    fn a_path_name_is_never_read_as_a_key() {
        let mut cfg = GhConfig { owner: "acme".into(), ..Default::default() };
        cfg.repos.insert("app".into(), "backend".into());
        cfg.repos.insert("backend".into(), "frontend".into());
        assert_eq!(cfg.full_for_name("backend").as_deref(), Some("acme/backend"));
        assert_eq!(cfg.full_for_name("nothing"), None);
        assert!(cfg.validate().unwrap_err().to_string().contains("key \"backend\" is also the repo name of \"app\""));
        cfg.repos.remove("backend");
        cfg.repos.insert("web".into(), "frontend".into());
        cfg.repos.insert("frontend-key".into(), "frontend-key".into());
        assert!(cfg.validate().is_ok(), "a key equal to its own repo name is fine");
        let mut mono = GhConfig { owner: "acme".into(), ..Default::default() };
        mono.repos.insert("acme-platform".into(), "acme-platform".into());
        mono.repos.insert("worker".into(), "acme-platform".into());
        assert!(mono.validate().is_ok(), "two keys for one repo, one named after it, stay valid");
    }

    #[test]
    fn a_key_renamed_to_the_same_repo_is_found() {
        let mut before = GhConfig { owner: "acme".into(), ..Default::default() };
        before.repos.insert("app".into(), "acme-app".into());
        before.repos.insert("old".into(), "acme-old".into());
        before.repos.insert("web".into(), "acme-web".into());
        let mut after = before.clone();
        after.repos.remove("app");
        after.repos.insert("frontend".into(), "acme/acme-app".into());
        after.repos.remove("old");
        assert_eq!(after.renamed_keys(&before), [("app".to_string(), "frontend".to_string())], "a dropped repo is no rename");
        assert!(before.renamed_keys(&before).is_empty());
    }

    #[test]
    fn pr_urls() {
        assert_eq!(
            parse_pr_url("https://github.com/acme/acme-app/pull/560").unwrap(),
            ("acme".into(), "acme-app".into(), 560)
        );
        assert!(parse_pr_url("https://github.com/a/b/issues/1").is_err());
        assert!(parse_pr_url("https://github.com/a/b\"){x}/pull/1").is_err());
    }

    /// PR URLs are built and read from the configured host's web base, so a GitHub Enterprise
    /// Server config takes its own PR URLs and refuses another host's.
    #[test]
    fn pr_urls_follow_the_configured_host() {
        let mut ghes = GhConfig { owner: "acme".into(), host: "github.acme.example".into(), ..Default::default() };
        ghes.repos.insert("app".into(), "acme-app".into());
        let url = "https://github.acme.example/acme/acme-app/pull/7";
        assert_eq!(ghes.pr_url("app#7").unwrap(), url);
        assert_eq!(ghes.pr_url(url).unwrap(), url);
        assert_eq!(ghes.own_pr(url).unwrap(), ("acme".into(), "acme-app".into(), 7));
        assert_eq!(ghes.repo_key_for_pr_url(url).as_deref(), Some("app"));
        assert!(ghes.own_pr("https://github.com/acme/acme-app/pull/7").is_err(), "another host");
        assert!(ghes.own_pr("https://github.acme.example.evil.example/acme/acme-app/pull/7").is_err());
        let com = GhConfig { owner: "acme".into(), repos: ghes.repos.clone(), ..Default::default() };
        assert_eq!(com.pr_url("app#7").unwrap(), "https://github.com/acme/acme-app/pull/7");
        assert!(com.own_pr(url).is_err());
        assert!(!is_slug("..") && !is_slug(".") && is_slug("docs.site"), "N3");
    }

    #[test]
    fn repos_resolve_by_key_or_name() {
        let mut c = GhConfig { name_prefixes: vec!["acme-".into()], ..Default::default() };
        c.repos.insert("cm".into(), "acme-cert-manager".into());
        c.clones = Some("/src".into());
        c.clone_dirs.insert("acme-deploy".into(), "acme-deploy-clone".into());
        assert_eq!(c.resolve("cm").unwrap().1, "acme-cert-manager");
        assert_eq!(c.resolve("acme-cert-manager").unwrap().0, "cm");
        assert!(c.resolve("nope").is_none());
        assert_eq!(c.clone_dir("acme-deploy").unwrap(), PathBuf::from("/src/acme-deploy-clone"));
        assert_eq!(c.resolve_service("cert-manager").unwrap().0, "cm");
        let two = GhConfig { name_prefixes: vec!["acme-".into(), "core-".into()], ..Default::default() };
        assert_eq!(
            (two.short_name("acme-core-api"), two.short_name("core-api"), two.short_name("api")),
            ("api", "api", "api")
        );
        assert_eq!(GhConfig::default().short_name("acme-api"), "acme-api", "no prefixes: the name");
    }

    #[test]
    fn a_pr_is_named_by_url_full_name_or_repo_key() {
        let mut c = GhConfig { owner: "acme".into(), name_prefixes: vec!["acme-".into()], ..Default::default() };
        c.repos.insert("app".into(), "acme-app".into());
        let want = "https://github.com/acme/acme-app/pull/522";
        for spec in [want, "https://github.com/acme/acme-app/pull/522/", "acme/acme-app#522"] {
            assert_eq!(c.pr_url(spec).unwrap(), want, "{spec}");
        }
        for spec in ["app#522", "acme-app#522"] {
            assert_eq!(c.pr_url(spec).unwrap(), want, "{spec}");
        }
        c.repos.insert("cm".into(), "acme-cert-manager".into());
        assert_eq!(c.pr_url("cert-manager#5").unwrap(), "https://github.com/acme/acme-cert-manager/pull/5");
        assert_eq!(c.pr_url("other/repo#7").unwrap(), "https://github.com/other/repo/pull/7");
        for bad in ["app", "app#", "app#x", "app#0", "nope#1", "a/b\"){x}#1", "https://github.com/a/b/issues/1"] {
            assert!(c.pr_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn directories_name_their_repo() {
        let mut c = GhConfig::default();
        c.repos.insert("cm".into(), "acme-cert-manager".into());
        c.repos.insert("landing".into(), "otherowner/acme-landing".into());
        c.repos.insert("dns-infra".into(), "acme-dns-infra".into());
        c.clones = Some("/src".into());
        assert_eq!(c.repo_for_path("/src/acme-landing/app").as_deref(), Some("acme-landing"));
        assert_eq!(c.repo_for_path("/src/.worktrees/landing-87-banner").as_deref(), Some("acme-landing"));
        assert_eq!(c.repo_for_path("/src/.worktrees/cm-billing/src").as_deref(), Some("acme-cert-manager"));
        assert_eq!(c.repo_for_path("/src/.worktrees/dns-infra-x").as_deref(), Some("acme-dns-infra"));
        assert_eq!(c.repo_for_path("/elsewhere"), None);
    }
}
