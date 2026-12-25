//! A PR's commits as GitHub holds them: which commits are the PR's own, whether a review of an older head still holds
//! on a head that only merged its base in, where the PR's own history starts, and whether one commit follows another.
//!
//! Never read in anyone's clone: whoever can write a clone owns its whole `.git` (objects, refs, config, hooks,
//! attributes), and git trusts all of it. Each question goes to a throwaway bare repository made for it, with loom's
//! own config only (no system or global config, no hooks, no attributes, no replace refs), which fetches the full
//! commit ids from the repo's GitHub URL, as loom builds it. A fetch checks every object's id against its content, so
//! the commits read are GitHub's. The answer is remembered by those ids, which never change what it is, so each
//! question costs one fetch. An answer git couldn't give (a failed fetch, an error) is never a yes, and is asked again.
//!
//! Nothing is fetched inside a database write or on `loom serve`'s database threads (`local_only`): a question asked
//! there that has no answer yet is a no for now, and waits for `answer_pending`, which runs outside them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::GhConfig;
use super::cmd::{GitIo, git_with};
use crate::config::Config;
use crate::domain::model::{Pr, PrState};

/// How many merges from the base a walk back from the head steps over before it gives up.
const MAX_BASE_MERGES: usize = 50;
/// What one fetch may take, and each read after it.
const FETCH_DEADLINE: Duration = Duration::from_secs(120);
const READ_DEADLINE: Duration = Duration::from_secs(60);
/// How long a question whose fetch failed waits before GitHub is asked again.
const RETRY_AFTER: Duration = Duration::from_secs(300);

/// A full 40-character commit id: the only kind a question takes, since a short one could name a ref.
pub fn is_full(sha: &str) -> bool {
    sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The base a PR is measured against: GitHub's tip of its base branch for an open PR, or the first parent of its
/// merge commit for a merged one.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Base {
    Tip(String),
    BeforeMerge(String),
}

impl Base {
    fn id(&self) -> &str {
        match self {
            Base::Tip(s) | Base::BeforeMerge(s) => s,
        }
    }

    fn rev(&self) -> String {
        match self {
            Base::Tip(s) => s.clone(),
            Base::BeforeMerge(m) => format!("{m}^1"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Ask {
    Owns {
        head: String,
        base: Base,
        sha: String,
    },
    Carries {
        head: String,
        base: Base,
        reviewed: String,
    },
    OwnTip {
        head: String,
        base: Base,
    },
    Follows {
        weak: String,
        rev: String,
    },
    /// The files in `rev`'s tree whose name is a numbered migration's.
    Numbered {
        rev: String,
    },
}

impl Ask {
    /// The commits to fetch: the tips the question walks back from. A commit asked about that isn't in their history
    /// is not fetched, and its answer is no.
    fn tips(&self) -> Vec<&str> {
        match self {
            Ask::Owns { head, base, .. } | Ask::Carries { head, base, .. } | Ask::OwnTip { head, base } => {
                vec![head.as_str(), base.id()]
            }
            Ask::Follows { rev, .. } | Ask::Numbered { rev } => vec![rev.as_str()],
        }
    }

    fn key(&self, repo: &str) -> String {
        use sha2::Digest;
        let text = format!("{}\0{self:?}", repo.to_ascii_lowercase());
        sha2::Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
    }
}

thread_local! {
    static LOCAL_ONLY: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// While one is held on this thread, nothing reaches the network: no fetch for a question, no lazy fetch of a partial
/// clone. Every database write holds one, and `loom serve`'s database threads hold one for good.
pub struct LocalOnly(());

pub fn local_only() -> LocalOnly {
    LOCAL_ONLY.with(|n| n.set(n.get() + 1));
    LocalOnly(())
}

impl Drop for LocalOnly {
    fn drop(&mut self) {
        LOCAL_ONLY.with(|n| n.set(n.get().saturating_sub(1)));
    }
}

pub(crate) fn network_allowed() -> bool {
    LOCAL_ONLY.with(|n| n.get() == 0)
}

/// The questions asked where nothing may be fetched, by repo, for `answer_pending`.
static PENDING: Mutex<BTreeSet<(String, Ask)>> = Mutex::new(BTreeSet::new());
/// When a question's fetch last failed, by its key.
static FAILED: Mutex<BTreeMap<String, Instant>> = Mutex::new(BTreeMap::new());

/// Answers the questions asked where nothing could be fetched: one fetch per repo for all of its questions. Run it
/// outside any database write and off `loom serve`'s database threads; the next read finds the answers.
pub fn answer_pending(cfg: &Config) {
    if !network_allowed() {
        return;
    }
    let pending = std::mem::take(&mut *PENDING.lock().unwrap_or_else(|e| e.into_inner()));
    let mut by_repo: BTreeMap<String, Vec<Ask>> = BTreeMap::new();
    for (repo, ask) in pending {
        if remembered(cfg, &ask.key(&repo)).is_none() {
            by_repo.entry(repo).or_default().push(ask);
        }
    }
    for (repo, asks) in by_repo {
        let _ = settle(cfg, &repo, &asks);
    }
}

/// The answer to `ask`: remembered, else read from GitHub now when the network may be reached, else None and the
/// question waits for `answer_pending`.
fn answer(cfg: &Config, repo: &str, ask: Ask) -> Option<String> {
    let key = ask.key(repo);
    if let Some(a) = remembered(cfg, &key) {
        return Some(a);
    }
    if !network_allowed() {
        PENDING.lock().unwrap_or_else(|e| e.into_inner()).insert((repo.to_string(), ask));
        return None;
    }
    let failed = FAILED.lock().unwrap_or_else(|e| e.into_inner()).get(&key).is_some_and(|t| t.elapsed() < RETRY_AFTER);
    if failed {
        return None;
    }
    settle(cfg, repo, std::slice::from_ref(&ask)).ok()?.into_iter().next().flatten()
}

/// Reads every question's answer from one throwaway repository and remembers each one git gave.
fn settle(cfg: &Config, repo: &str, asks: &[Ask]) -> Result<Vec<Option<String>>, String> {
    let fail = |asks: &[Ask], why: String| {
        let mut f = FAILED.lock().unwrap_or_else(|e| e.into_inner());
        for a in asks {
            f.insert(a.key(repo), Instant::now());
        }
        why
    };
    let probe = Probe::open(&cfg.gh, repo).map_err(|e| fail(asks, e))?;
    let tips: BTreeSet<&str> = asks.iter().flat_map(Ask::tips).collect();
    probe.fetch(&tips.into_iter().collect::<Vec<_>>()).map_err(|e| fail(asks, e))?;
    let mut out = Vec::new();
    for ask in asks {
        match probe.answer(ask) {
            Ok(a) => {
                remember(cfg, &ask.key(repo), &a);
                out.push(Some(a));
            }
            Err(e) => {
                fail(std::slice::from_ref(ask), e);
                out.push(None);
            }
        }
    }
    Ok(out)
}

/// Where the answers are kept: beside loom's database, one file per question. A test build keeps them beside its
/// test remote, never in a real store's folder.
#[cfg(not(feature = "test-fault"))]
fn answers_dir(cfg: &Config) -> Option<PathBuf> {
    Some(cfg.store.db_path().ok()?.parent()?.join("git-answers"))
}

#[cfg(feature = "test-fault")]
fn answers_dir(cfg: &Config) -> Option<PathBuf> {
    test_remote(&cfg.gh).map(|r| PathBuf::from(format!("{r}.answers")))
}

fn remembered(cfg: &Config, key: &str) -> Option<String> {
    std::fs::read_to_string(answers_dir(cfg)?.join(key)).ok()
}

fn remember(cfg: &Config, key: &str, answer: &str) {
    let Some(dir) = answers_dir(cfg) else { return };
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let part = dir.join(format!(".{key}.{}", std::process::id()));
    if std::fs::write(&part, answer).is_ok() {
        let _ = std::fs::rename(&part, dir.join(key));
    }
}

/// The URL loom fetches `repo` (`owner/name`) from: its GitHub web address. A test build reads only its test remote
/// and reaches no GitHub.
#[cfg(not(feature = "test-fault"))]
fn remote_url(gh: &GhConfig, repo: &str) -> Result<String, String> {
    Ok(format!("{}/{repo}.git", gh.web()))
}

#[cfg(feature = "test-fault")]
fn remote_url(gh: &GhConfig, repo: &str) -> Result<String, String> {
    test_remote(gh).ok_or_else(|| format!("a test build reads {repo} only from a test remote"))
}

#[cfg(feature = "test-fault")]
fn test_remote(gh: &GhConfig) -> Option<String> {
    gh.git_remote.clone().or_else(|| std::env::var("LOOM_TEST_GIT_REMOTE").ok()).filter(|r| !r.is_empty())
}

/// A throwaway bare repository with loom's own config only, removed when dropped.
struct Probe {
    dir: PathBuf,
    env: Vec<(&'static str, std::ffi::OsString)>,
    options: Vec<String>,
}

impl Probe {
    fn open(gh: &GhConfig, repo: &str) -> Result<Probe, String> {
        static N: AtomicU64 = AtomicU64::new(0);
        let url = remote_url(gh, repo)?;
        let scheme = match url.split_once("://") {
            Some((s, _)) => s.to_ascii_lowercase(),
            None => "file".to_string(),
        };
        let dir = std::env::temp_dir().join(format!(
            "loom-heads-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
        let home: std::ffi::OsString = dir.join("home").into();
        let mut env = vec![
            ("HOME", home.clone()),
            ("XDG_CONFIG_HOME", home),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
            ("GIT_CONFIG_GLOBAL", null_file().into()),
            ("GIT_ATTR_NOSYSTEM", "1".into()),
            ("GIT_NO_REPLACE_OBJECTS", "1".into()),
        ];
        // The token reaches git only in its environment, as a header for this host: never in an argument, a URL or
        // a log.
        if scheme == "https"
            && let Some(token) = token(gh)
        {
            use base64::Engine;
            let basic = base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{token}"));
            env.push(("GIT_CONFIG_COUNT", "1".into()));
            env.push(("GIT_CONFIG_KEY_0", format!("http.{}/.extraHeader", gh.web()).into()));
            env.push(("GIT_CONFIG_VALUE_0", format!("Authorization: Basic {basic}").into()));
        }
        let no_hooks = dir.join("no-hooks");
        let options = vec![
            format!("core.hooksPath={}", no_hooks.display()),
            format!("core.attributesFile={}", null_file()),
            "core.fsmonitor=false".into(),
            "core.commitGraph=false".into(),
            "gc.auto=0".into(),
            "maintenance.auto=false".into(),
            "credential.helper=".into(),
            "protocol.allow=never".into(),
            format!("protocol.{scheme}.allow=always"),
        ];
        let probe = Probe { dir, env, options };
        probe.git(&["init", "--quiet", "--bare", "."], READ_DEADLINE)?;
        // A partial clone of GitHub's repo: commits and trees now, a file's content only when a merge needs it.
        for (key, value) in [
            ("remote.origin.url", url.as_str()),
            ("remote.origin.promisor", "true"),
            ("remote.origin.partialclonefilter", "blob:none"),
            ("core.repositoryformatversion", "1"),
            ("extensions.partialclone", "origin"),
        ] {
            probe.git(&["config", key, value], READ_DEADLINE)?;
        }
        Ok(probe)
    }

    fn repo(&self) -> PathBuf {
        self.dir.join("repo.git")
    }

    /// git in the probe, as loom configured it, with a clean environment.
    fn run(&self, args: &[&str], deadline: Duration) -> Result<std::process::Output, String> {
        let repo = self.repo();
        let _ = std::fs::create_dir_all(&repo);
        let mut all: Vec<&str> = Vec::new();
        for o in &self.options {
            all.extend(["-c", o.as_str()]);
        }
        all.extend(args);
        let io = GitIo { env: self.env.clone(), deadline, isolated: true, clean: true, ..GitIo::default() };
        git_with(&repo, &all, &io).map_err(|e| format!("cannot run git: {e}"))
    }

    fn git(&self, args: &[&str], deadline: Duration) -> Result<String, String> {
        let out = self.run(args, deadline)?;
        if !out.status.success() {
            return Err(format!("git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    fn fetch(&self, ids: &[&str]) -> Result<(), String> {
        let mut args = vec!["fetch", "--quiet", "--no-tags", "--no-write-fetch-head", "--filter=blob:none", "origin"];
        args.extend(ids);
        self.git(&args, FETCH_DEADLINE).map(|_| ())
    }

    fn has(&self, sha: &str) -> Result<bool, String> {
        let out = self.run(&["cat-file", "-e", &format!("{sha}^{{commit}}")], READ_DEADLINE)?;
        Ok(out.status.success())
    }

    /// Whether `a` is in `b`'s history: git's yes (exit 0) or no (exit 1); anything else is an error, never a no.
    fn ancestor(&self, a: &str, b: &str) -> Result<bool, String> {
        let out = self.run(&["merge-base", "--is-ancestor", a, b], READ_DEADLINE)?;
        match out.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(format!("git merge-base --is-ancestor: {}", String::from_utf8_lossy(&out.stderr).trim())),
        }
    }

    fn tree(&self, rev: &str) -> Result<String, String> {
        self.git(&["rev-parse", "--verify", &format!("{rev}^{{tree}}")], READ_DEADLINE)
    }

    fn answer(&self, ask: &Ask) -> Result<String, String> {
        let yes = |b: bool| if b { "yes" } else { "no" }.to_string();
        match ask {
            Ask::Owns { head, base, sha } => {
                let owns = self.has(sha)? && self.ancestor(sha, head)? && !self.ancestor(sha, &base.rev())?;
                Ok(yes(owns))
            }
            Ask::Follows { weak, rev } => {
                let follows = self.has(weak)? && self.ancestor(weak, rev)? && !self.ancestor(rev, weak)?;
                Ok(yes(follows))
            }
            Ask::Carries { head, base, reviewed } => self.carries(head, &base.rev(), reviewed),
            Ask::OwnTip { head, base } => self.own_tip(head, &base.rev()),
            Ask::Numbered { rev } => {
                let all = self.git(&["ls-tree", "-r", "--name-only", rev], READ_DEADLINE)?;
                let numbered = all.lines().filter(|p| crate::domain::ops::council::migration_number(p).is_some());
                Ok(numbered.collect::<Vec<_>>().join("\n"))
            }
        }
    }

    /// "tree" when the head has the reviewed tree, "merge" when every commit since only merged the base in and the
    /// head's tree is exactly a clean merge of that base into the reviewed head, else "no".
    fn carries(&self, head: &str, base: &str, reviewed: &str) -> Result<String, String> {
        if !self.has(reviewed)? || !self.ancestor(reviewed, head)? {
            return Ok("no".into());
        }
        let head_tree = self.tree(head)?;
        if self.tree(reviewed)? == head_tree {
            return Ok("tree".into());
        }
        let since =
            self.git(&["rev-list", "--no-merges", head, &format!("^{reviewed}"), &format!("^{base}")], READ_DEADLINE)?;
        if !since.is_empty() {
            return Ok("no".into());
        }
        let base_in = self.git(&["merge-base", base, head], READ_DEADLINE)?;
        // A merge git can't redo cleanly (exit 1, a conflict) doesn't carry.
        let redone = self.run(&["merge-tree", "--write-tree", reviewed, &base_in], READ_DEADLINE)?;
        match redone.status.code() {
            Some(0) => {
                let tree =
                    String::from_utf8_lossy(&redone.stdout).lines().next().unwrap_or_default().trim().to_string();
                Ok(if tree == head_tree { "merge" } else { "no" }.into())
            }
            Some(1) => Ok("no".into()),
            _ => Err(format!("git merge-tree: {}", String::from_utf8_lossy(&redone.stderr).trim())),
        }
    }

    /// The newest commit of the head's history that is not a merge of the base into it.
    fn own_tip(&self, head: &str, base: &str) -> Result<String, String> {
        let mut at = head.to_string();
        for _ in 0..MAX_BASE_MERGES {
            let line = self.git(&["rev-list", "--parents", "-n", "1", &at], READ_DEADLINE)?;
            let shas: Vec<&str> = line.split_whitespace().collect();
            match shas.as_slice() {
                [_, first, from] if self.ancestor(from, base)? => at = first.to_string(),
                _ => break,
            }
        }
        Ok(at)
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn null_file() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

/// The token `gh` holds for this GitHub, for a private repo; None reads a public one.
fn token(gh: &GhConfig) -> Option<String> {
    let host = if gh.host.is_empty() { "github.com" } else { gh.host.as_str() };
    let out = super::cmd::run_on_env(host, &[], &["auth", "token", "--hostname", host], None, READ_DEADLINE).ok()?;
    let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.success && !token.is_empty()).then_some(token)
}

/// Whether `rev` has `weak` as a proper ancestor in `repo` (`owner/name` or a configured name): a later commit than
/// it, on top of it. False whenever it can't be told yet: a short id, a commit GitHub doesn't have, the same commit.
pub fn follows(cfg: &Config, repo: &str, weak: &str, rev: &str) -> bool {
    let (weak, rev) = (weak.to_ascii_lowercase(), rev.to_ascii_lowercase());
    if !is_full(&weak) || !is_full(&rev) || weak == rev {
        return false;
    }
    let Some(full) = full_repo(&cfg.gh, repo) else { return false };
    answer(cfg, &full, Ask::Follows { weak, rev }).as_deref() == Some("yes")
}

/// The numbered migration files in commit `rev` (in full) of `repo` (`owner/name`), as GitHub holds it. None until
/// it was read.
pub fn numbered_files(cfg: &Config, repo: &str, rev: &str) -> Option<Vec<String>> {
    let rev = rev.to_ascii_lowercase();
    if !is_full(&rev) {
        return None;
    }
    let list = answer(cfg, repo, Ask::Numbered { rev })?;
    Some(list.lines().map(str::to_string).collect())
}

/// `owner/name` for a repo as loom names it.
fn full_repo(gh: &GhConfig, repo: &str) -> Option<String> {
    if repo.contains('/') {
        return Some(repo.to_string());
    }
    let (key, _) = gh.resolve(repo)?;
    gh.repo_full(gh.repos.get(&key)?).ok()
}

/// A PR's commits as GitHub names them: its head, and its base (GitHub's base tip for an open PR, the merge's first
/// parent for a merged one).
pub struct PrCommits<'a> {
    cfg: &'a Config,
    repo: String,
    head: String,
    base: Base,
}

impl<'a> PrCommits<'a> {
    /// None when GitHub's ids for it aren't all known in full.
    pub fn of(cfg: &'a Config, pr: &Pr) -> Option<PrCommits<'a>> {
        let head = pr.head_sha.clone().filter(|h| is_full(h))?.to_ascii_lowercase();
        let open = matches!(pr.state, PrState::Open | PrState::Draft);
        let base = match (&pr.merge_sha, open) {
            (_, true) => Base::Tip(pr.detail.base_sha.clone().filter(|b| is_full(b))?.to_ascii_lowercase()),
            (Some(m), false) if is_full(m) => Base::BeforeMerge(m.to_ascii_lowercase()),
            _ => return None,
        };
        Some(PrCommits { cfg, repo: pr.repo.clone(), head, base })
    }

    fn ask(&self, ask: Ask) -> Option<String> {
        answer(self.cfg, &self.repo, ask)
    }

    /// `sha` (in full) is one of the PR's own commits: in its head's history and not in its base's.
    pub fn owns(&self, sha: &str) -> bool {
        let sha = sha.to_ascii_lowercase();
        is_full(&sha)
            && self.ask(Ask::Owns { head: self.head.clone(), base: self.base.clone(), sha }).as_deref() == Some("yes")
    }

    fn carry(&self, reviewed: &str) -> Option<String> {
        let reviewed = reviewed.to_ascii_lowercase();
        if !is_full(&reviewed) {
            return None;
        }
        self.ask(Ask::Carries { head: self.head.clone(), base: self.base.clone(), reviewed })
    }

    /// A review of `reviewed` (in full) still holds on the head: the head has its tree, or every commit since only
    /// merged the base in and the head's tree is exactly a clean merge of that base into the reviewed head.
    pub fn carries(&self, reviewed: &str) -> bool {
        matches!(self.carry(reviewed).as_deref(), Some("tree" | "merge"))
    }

    /// Whether the head has exactly the tree `reviewed` had.
    pub fn same_tree(&self, reviewed: &str) -> bool {
        self.carry(reviewed).as_deref() == Some("tree")
    }

    /// The newest commit of the head's history that is not a merge of the base into it: the head itself unless
    /// "update branch" merges sit on top. None until GitHub's commits were read.
    pub fn own_tip(&self) -> Option<String> {
        self.ask(Ask::OwnTip { head: self.head.clone(), base: self.base.clone() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_full_commit_id_is_asked() {
        assert!(is_full("1234567abcdef0123456789abcdef0123456789a"));
        assert!(!is_full("1234567"), "a short id could name a ref");
        assert!(!is_full("refs/heads/main-not-a-sha-but-forty-char"));
    }

    #[test]
    fn a_question_is_known_by_its_repo_and_ids() {
        let ask = |sha: &str| Ask::Follows { weak: sha.into(), rev: "b".repeat(40) };
        assert_eq!(ask(&"a".repeat(40)).key("acme/app"), ask(&"a".repeat(40)).key("ACME/app"));
        assert_ne!(ask(&"a".repeat(40)).key("acme/app"), ask(&"c".repeat(40)).key("acme/app"));
        assert_ne!(ask(&"a".repeat(40)).key("acme/app"), ask(&"a".repeat(40)).key("acme/web"));
    }

    #[test]
    fn nothing_is_fetched_while_local_only_holds() {
        assert!(network_allowed());
        let held = local_only();
        assert!(!network_allowed());
        drop(held);
        assert!(network_allowed());
    }
}
