//! A PR's commits as GitHub holds them: which commits are the PR's own, whether a review of an older head still holds
//! on a head that only merged its base in, where the PR's own history starts, and whether one commit follows another.
//!
//! Never read in anyone's clone: whoever can write a clone owns its whole `.git` (objects, refs, config, hooks,
//! attributes), and git trusts all of it. Each question goes to a throwaway bare repository made for it, with loom's
//! own config only (no system or global config, no hooks, no attributes, no replace refs), which fetches the full
//! commit ids from the repo's GitHub URL, as loom builds it. A fetch checks every object's id against its content, so
//! the commits read are GitHub's. The repository is made new under a random name in loom's own data folder, and loom
//! refuses one that is already there, so nothing planted in it is read. The answer is kept in loom's database by those
//! ids, which never change what it is, so each question costs one fetch; the merge itself asks again
//! (`fresh`). An answer git couldn't give (a failed fetch, an error, a fetch past `MAX_FETCH_BYTES`) is never a yes,
//! is never kept, and is asked again.
//!
//! Nothing is fetched inside a database write or on `loom serve`'s database threads (`local_only`): a question asked
//! there that has no answer yet is a no for now, and waits for `answer_pending`, which runs outside them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::GhConfig;
use super::cmd::{GitIo, git_with};
use crate::config::Config;
use crate::domain::model::{Pr, PrState};
use crate::store::{Reader, Tx};

/// How many merges from the base a walk back from the head steps over before it gives up.
const MAX_BASE_MERGES: usize = 50;
/// What one fetch may take, and each read after it.
const FETCH_DEADLINE: Duration = Duration::from_secs(120);
const READ_DEADLINE: Duration = Duration::from_secs(60);
/// How long a question whose fetch failed waits before GitHub is asked again.
const RETRY_AFTER: Duration = Duration::from_secs(300);
/// The most one fetch may write; past it the fetch is stopped and the question has no answer.
const MAX_FETCH_BYTES: u64 = 512 * 1024 * 1024;
/// Where an answer is kept in the database's `meta`, by its question's key.
const META: &str = "git_answer.";
/// What git is given of loom's own environment besides what finds programs: how to reach GitHub through a proxy, and
/// which certificates to trust.
const NETWORK_ENV: &[&str] = &[
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
];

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

thread_local! {
    static FRESH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// While one is held on this thread, every question is asked of GitHub again: no kept answer is trusted. The check
/// right before a merge holds one.
pub struct Fresh(());

pub fn fresh() -> Fresh {
    FRESH.with(|n| n.set(n.get() + 1));
    Fresh(())
}

impl Drop for Fresh {
    fn drop(&mut self) {
        FRESH.with(|n| n.set(n.get().saturating_sub(1)));
    }
}

fn is_fresh() -> bool {
    FRESH.with(|n| n.get() > 0)
}

/// The questions asked where nothing may be fetched, by repo, for `answer_pending`.
static PENDING: Mutex<BTreeSet<(String, Ask)>> = Mutex::new(BTreeSet::new());
/// When a question's fetch last failed, by its key.
static FAILED: Mutex<BTreeMap<String, Instant>> = Mutex::new(BTreeMap::new());
/// Why a question couldn't be answered from GitHub last (no trusted git, a renamed repo, a fetch too big or too
/// slow), and when, by the question's key; cleared once it is answered.
static TROUBLE: Mutex<BTreeMap<String, (Instant, String)>> = Mutex::new(BTreeMap::new());
thread_local! {
    /// This thread's own: what it found last, whatever another thread found since.
    static MY_TROUBLE: std::cell::RefCell<BTreeMap<String, (Instant, String)>> =
        const { std::cell::RefCell::new(BTreeMap::new()) };
}

/// Why the question `key` went unanswered in the last 5 minutes, for a refusal to say: what this thread found, else
/// any.
fn trouble(key: &str) -> Option<String> {
    let recent =
        |t: &BTreeMap<String, (Instant, String)>| t.get(key).filter(|(at, _)| at.elapsed() < RETRY_AFTER).map(|(_, w)| w.clone());
    MY_TROUBLE.with(|t| recent(&t.borrow())).or_else(|| recent(&TROUBLE.lock().unwrap_or_else(|e| e.into_inner())))
}

/// Keeps (or with None clears) why the questions `keys` went unanswered: git's first line only, at most 300
/// characters.
fn set_trouble(keys: &[String], why: Option<&str>) {
    let why = why.map(|w| w.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(300).collect::<String>());
    let mut all = TROUBLE.lock().unwrap_or_else(|e| e.into_inner());
    MY_TROUBLE.with(|mine| {
        let mut mine = mine.borrow_mut();
        for key in keys {
            match &why {
                Some(w) => {
                    mine.insert(key.clone(), (Instant::now(), w.clone()));
                    all.insert(key.clone(), (Instant::now(), w.clone()));
                }
                None => {
                    mine.remove(key);
                    all.remove(key);
                }
            }
        }
    });
}
/// The answers this process read from GitHub, by key; and those not yet written to the database (`save`).
static ANSWERS: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());
static UNSAVED: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// Answers the questions asked where nothing could be fetched: one fetch per repo for all of its questions. Run it
/// outside any database write and off `loom serve`'s database threads; `save` keeps the answers.
pub fn answer_pending(cfg: &Config) {
    if !network_allowed() {
        return;
    }
    let pending = std::mem::take(&mut *PENDING.lock().unwrap_or_else(|e| e.into_inner()));
    let mut by_repo: BTreeMap<String, Vec<Ask>> = BTreeMap::new();
    for (repo, ask) in pending {
        let known = ANSWERS.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&ask.key(&repo));
        if !known {
            by_repo.entry(repo).or_default().push(ask);
        }
    }
    for (repo, asks) in by_repo {
        let _ = settle(cfg, &repo, &asks);
    }
}

/// Whether answers wait for `save`.
pub fn unsaved() -> bool {
    !UNSAVED.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}

/// Writes the answers read from GitHub since the last save into the database, each under its question's key.
pub fn save(tx: &mut dyn Tx) -> crate::error::Result<()> {
    let answers = std::mem::take(&mut *UNSAVED.lock().unwrap_or_else(|e| e.into_inner()));
    for (key, answer) in &answers {
        tx.set_meta(&format!("{META}{key}"), answer)?;
    }
    Ok(())
}

/// The answer to `ask`: kept (in this process, else in the database), else read from GitHub now when the network may
/// be reached, else None and the question waits for `answer_pending`. While `fresh` holds, only GitHub's answer now.
fn answer(r: &dyn Reader, cfg: &Config, repo: &str, ask: Ask) -> Option<String> {
    let key = ask.key(repo);
    if !is_fresh() {
        let kept = ANSWERS.lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned();
        if let Some(a) = kept.or_else(|| r.meta(&format!("{META}{key}")).ok().flatten()) {
            return Some(a);
        }
    }
    if !network_allowed() {
        PENDING.lock().unwrap_or_else(|e| e.into_inner()).insert((repo.to_string(), ask));
        return None;
    }
    let failed = FAILED.lock().unwrap_or_else(|e| e.into_inner()).get(&key).is_some_and(|t| t.elapsed() < RETRY_AFTER);
    if failed && !is_fresh() {
        return None;
    }
    settle(cfg, repo, std::slice::from_ref(&ask)).ok()?.into_iter().next().flatten()
}

/// Reads every question's answer from one throwaway repository and remembers each one git gave.
fn settle(cfg: &Config, repo: &str, asks: &[Ask]) -> Result<Vec<Option<String>>, String> {
    let keys = |asks: &[Ask]| asks.iter().map(|a| a.key(repo)).collect::<Vec<_>>();
    let fail = |asks: &[Ask], why: String| {
        set_trouble(&keys(asks), Some(&why));
        let mut f = FAILED.lock().unwrap_or_else(|e| e.into_inner());
        for a in asks {
            f.insert(a.key(repo), Instant::now());
        }
        why
    };
    let probe = Probe::open(cfg, repo).map_err(|e| fail(asks, e))?;
    let tips: BTreeSet<&str> = asks.iter().flat_map(Ask::tips).collect();
    probe.fetch(&tips.into_iter().collect::<Vec<_>>()).map_err(|e| fail(asks, e))?;
    set_trouble(&keys(asks), None);
    let mut out = Vec::new();
    for ask in asks {
        match probe.answer(ask) {
            Ok(a) => {
                remember(&ask.key(repo), &a);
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

fn remember(key: &str, answer: &str) {
    ANSWERS.lock().unwrap_or_else(|e| e.into_inner()).insert(key.to_string(), answer.to_string());
    UNSAVED.lock().unwrap_or_else(|e| e.into_inner()).insert(key.to_string(), answer.to_string());
}

/// Where the throwaway repositories are made: loom's own data folder, beside its database. A test build makes them
/// beside its test remote.
#[cfg(not(feature = "test-fault"))]
fn probes_dir(cfg: &Config) -> Result<PathBuf, String> {
    let db = cfg.store.db_path().map_err(|e| e.message)?;
    Ok(db.parent().ok_or("loom's database has no folder")?.join("git-probes"))
}

#[cfg(feature = "test-fault")]
fn probes_dir(cfg: &Config) -> Result<PathBuf, String> {
    test_remote(&cfg.gh).map(|r| PathBuf::from(format!("{r}.probes"))).ok_or_else(|| "no test remote".into())
}

/// Where loom looks for the git it runs for the merge gate and `pr prove`, never the caller's PATH, so a `git`
/// someone put first on it never sees loom's GitHub sign-in or forges a proof. A place counts only when its git passes
/// `trusted`.
#[cfg(all(unix, not(target_os = "macos")))]
const GIT_PLACES: [&str; 4] =
    ["/usr/bin/git", "/usr/local/bin/git", "/opt/homebrew/bin/git", "/home/linuxbrew/.linuxbrew/bin/git"];
/// On a Mac, `/usr/bin/git` is a launcher that picks the real git through a cache the user's programs can write, so
/// it is never taken: the Command Line Tools' or Xcode's own git is.
#[cfg(target_os = "macos")]
const GIT_PLACES: [&str; 4] = [
    "/Library/Developer/CommandLineTools/usr/bin/git",
    "/Applications/Xcode.app/Contents/Developer/usr/bin/git",
    "/opt/homebrew/bin/git",
    "/usr/local/bin/git",
];
#[cfg(windows)]
const GIT_PLACES: [&str; 4] = [
    r"C:\Program Files\Git\cmd\git.exe",
    r"C:\Program Files\Git\bin\git.exe",
    r"C:\Program Files (x86)\Git\cmd\git.exe",
    r"C:\Program Files\Git\mingw64\bin\git.exe",
];

#[cfg(feature = "test-fault")]
thread_local! {
    /// A test's own places, in place of `GIT_PLACES` (`test_git_places`).
    static TEST_PLACES: std::cell::RefCell<Option<Vec<PathBuf>>> = const { std::cell::RefCell::new(None) };
}

/// A test build looks for git in `places` on this thread instead of `GIT_PLACES` (None: `GIT_PLACES` again). A test
/// build's `LOOM_TEST_GIT_PLACES` (a PATH-style list) does the same for a whole process.
#[cfg(feature = "test-fault")]
pub fn test_git_places(places: Option<Vec<PathBuf>>) {
    TEST_PLACES.with(|t| *t.borrow_mut() = places);
}

fn git_places() -> Vec<PathBuf> {
    #[cfg(feature = "test-fault")]
    {
        if let Some(places) = TEST_PLACES.with(|t| t.borrow().clone()) {
            return places;
        }
        if let Some(list) = std::env::var_os("LOOM_TEST_GIT_PLACES") {
            return std::env::split_paths(&list).collect();
        }
    }
    GIT_PLACES.iter().map(PathBuf::from).collect()
}

/// The git loom runs for the merge gate and `pr prove`: the first of its places whose git only the system's owner
/// can change (`trusted`); None when there is none.
pub(crate) fn trusted_git_here() -> Option<PathBuf> {
    git_places().into_iter().find(|p| trusted(p))
}

/// Why loom has no git to trust here, and what to install.
pub(crate) fn no_trusted_git() -> String {
    let install = if cfg!(target_os = "macos") {
        "install the Command Line Tools (`xcode-select --install`); loom never runs /usr/bin/git's launcher, a \
         Homebrew git or one on PATH"
    } else if cfg!(windows) {
        "install Git for Windows for all users, under Program Files"
    } else {
        "install git from the system's packages, as /usr/bin/git owned by root"
    };
    format!("loom found no git that only the system's owner can change: {install}")
}

/// Whether `path` is a git only root can change: it and every folder above it, as named and as resolved, are owned
/// by root and writable by no one else. A link on the way counts when root owns it in a folder only root can write.
#[cfg(unix)]
fn trusted(path: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let roots = |m: &std::fs::Metadata| m.uid() == 0 && m.mode() & 0o022 == 0;
    let Ok(real) = std::fs::canonicalize(path) else { return false };
    let real_ok = std::fs::symlink_metadata(&real).is_ok_and(|m| m.is_file() && roots(&m))
        && real.ancestors().skip(1).all(|p| std::fs::symlink_metadata(p).is_ok_and(|m| roots(&m)));
    let named_ok = std::fs::symlink_metadata(path).is_ok_and(|m| m.uid() == 0)
        && path.ancestors().skip(1).all(|p| {
            std::fs::symlink_metadata(p).is_ok_and(|m| m.uid() == 0 && (m.file_type().is_symlink() || roots(&m)))
        });
    real_ok && named_ok
}

/// Whether `path` is a git installed under Program Files where this user can't write: neither in its folder nor in
/// any folder up to Program Files itself.
#[cfg(windows)]
fn trusted(path: &std::path::Path) -> bool {
    let Ok(real) = std::fs::canonicalize(path) else { return false };
    if !real.is_file() {
        return false;
    }
    let text = real.to_string_lossy().to_ascii_lowercase();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    let program_files = |t: &str| t.get(1..).is_some_and(|t| t.starts_with(r":\program files\") || t.starts_with(r":\program files (x86)\"));
    if !program_files(text) {
        return false;
    }
    let writable = |dir: &std::path::Path| {
        let probe = dir.join(format!(".loom-write-check-{}", std::process::id()));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
            Ok(_) => {
                let _ = std::fs::remove_file(&probe);
                true
            }
            Err(_) => false,
        }
    };
    for dir in real.ancestors().skip(1) {
        if writable(dir) {
            return false;
        }
        let name = dir.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase());
        if matches!(name.as_deref(), Some("program files" | "program files (x86)")) {
            break;
        }
    }
    true
}

/// Makes `root` a real folder of this user's if it isn't there; refuses a link, anything not a folder, or a folder
/// another user owns, so the probes are never made where someone else points or can write.
fn own_folder(root: &std::path::Path) -> Result<(), String> {
    match std::fs::symlink_metadata(root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = root.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("cannot make {}: {e}", parent.display()))?;
            }
            new_private_dir(root)
        }
        Err(e) => Err(format!("cannot read {}: {e}", root.display())),
        Ok(m) if m.file_type().is_symlink() || !m.is_dir() => Err(format!(
            "{} isn't a folder of loom's own (a link or a file): loom won't make probes there",
            root.display()
        )),
        Ok(m) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                // SAFETY: geteuid never fails.
                if m.uid() != unsafe { libc::geteuid() } {
                    return Err(format!("{} belongs to another user: loom won't make probes there", root.display()));
                }
            }
            let _ = m;
            Ok(())
        }
    }
}

/// Removes probes a crash left behind: real folders under `root` with a probe's 32-hex name, untouched for a day.
/// Links are never followed, nor removed.
fn sweep_old_probes(root: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    let day = Duration::from_secs(24 * 60 * 60);
    let now = crate::clock::file_now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let is_probe = name.to_str().is_some_and(|n| n.len() == 32 && n.bytes().all(|b| b.is_ascii_hexdigit()));
        let old = std::fs::symlink_metadata(entry.path())
            .is_ok_and(|m| m.is_dir() && m.modified().is_ok_and(|t| now.duration_since(t).is_ok_and(|age| age > day)));
        if is_probe && old {
            // `remove_dir_all` never follows a link inside the folder.
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Makes `path` as a new folder only this user may enter (0700). Fails if anything is already there, so a folder
/// someone made or filled beforehand is never used.
fn new_private_dir(path: &std::path::Path) -> Result<(), String> {
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(path).map_err(|e| format!("cannot make {} as a new folder: {e}", path.display()))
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
    git: PathBuf,
    dir: PathBuf,
    env: Vec<(&'static str, std::ffi::OsString)>,
    options: Vec<String>,
    repo_name: String,
}

impl Probe {
    fn open(cfg: &Config, repo: &str) -> Result<Probe, String> {
        let gh = &cfg.gh;
        let url = remote_url(gh, repo)?;
        let scheme = match url.split_once("://") {
            Some((s, _)) => s.to_ascii_lowercase(),
            None => "file".to_string(),
        };
        let git = trusted_git_here().ok_or_else(no_trusted_git)?;
        let root = probes_dir(cfg)?;
        own_folder(&root)?;
        sweep_old_probes(&root);
        let name = crate::server::random_hex(16).map_err(|e| e.message)?;
        let dir = root.join(name);
        new_private_dir(&dir)?;
        // From here the folder is the probe's, and removed with it.
        let mut probe = Probe { git, dir, env: Vec::new(), options: Vec::new(), repo_name: repo.to_string() };
        new_private_dir(&probe.dir.join("home"))?;
        new_private_dir(&probe.repo())?;
        let home: std::ffi::OsString = probe.dir.join("home").into();
        let mut env = vec![
            ("HOME", home.clone()),
            ("XDG_CONFIG_HOME", home),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
            ("GIT_CONFIG_GLOBAL", null_file().into()),
            ("GIT_ATTR_NOSYSTEM", "1".into()),
            ("GIT_NO_REPLACE_OBJECTS", "1".into()),
        ];
        let token = if scheme == "https" { super::host::git_token(gh) } else { None };
        // With loom's own sign-in, how to reach GitHub comes from the owner's config only; with `gh`'s (which the
        // caller could run anyway), from loom's environment.
        for k in NETWORK_ENV {
            let v = match &token {
                Some((_, true)) => gh.git_env.get(*k).map(std::ffi::OsString::from),
                _ => std::env::var_os(k),
            };
            if let Some(v) = v {
                env.push((*k, v));
            }
        }
        // The token reaches git only in its environment, as a header for this host: never in an argument, a URL or
        // a log.
        if let Some((token, _)) = token {
            use base64::Engine;
            let basic = base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{token}"));
            env.push(("GIT_CONFIG_COUNT", "1".into()));
            env.push(("GIT_CONFIG_KEY_0", format!("http.{}/.extraHeader", gh.web()).into()));
            env.push(("GIT_CONFIG_VALUE_0", format!("Authorization: Basic {basic}").into()));
        }
        let no_hooks = probe.dir.join("no-hooks");
        probe.options = vec![
            format!("core.hooksPath={}", no_hooks.display()),
            format!("core.attributesFile={}", null_file()),
            "core.fsmonitor=false".into(),
            "core.commitGraph=false".into(),
            "gc.auto=0".into(),
            "maintenance.auto=false".into(),
            "credential.helper=".into(),
            // A redirect could take the token's header to another host; a renamed repo is refused instead.
            "http.followRedirects=false".into(),
            "protocol.allow=never".into(),
            format!("protocol.{scheme}.allow=always"),
        ];
        probe.env = env;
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
        self.run_with(args, deadline, &[])
    }

    fn run_with(
        &self,
        args: &[&str],
        deadline: Duration,
        extra: &[(&'static str, &str)],
    ) -> Result<std::process::Output, String> {
        let mut all: Vec<&str> = Vec::new();
        for o in &self.options {
            all.extend(["-c", o.as_str()]);
        }
        all.extend(args);
        let mut env = self.env.clone();
        env.extend(extra.iter().map(|(k, v)| (*k, std::ffi::OsString::from(v))));
        let io =
            GitIo { env, deadline, isolated: true, clean: true, program: Some(self.git.clone()), ..GitIo::default() };
        git_with(&self.repo(), &all, &io).map_err(|e| format!("cannot run git: {e}"))
    }

    fn git(&self, args: &[&str], deadline: Duration) -> Result<String, String> {
        let out = self.run(args, deadline)?;
        if !out.status.success() {
            return Err(format!("git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    /// Fetches `ids` from GitHub, stopped once it has written `MAX_FETCH_BYTES` or run `FETCH_DEADLINE`.
    fn fetch(&self, ids: &[&str]) -> Result<(), String> {
        let mut cmd = std::process::Command::new(&self.git);
        cmd.env_clear();
        for k in super::cmd::KEPT_ENV {
            if let Some(v) = std::env::var_os(k) {
                cmd.env(k, v);
            }
        }
        cmd.envs(self.env.iter().map(|(k, v)| (k, v))).env("GIT_TERMINAL_PROMPT", "0");
        cmd.arg("-C").arg(self.repo());
        for o in &self.options {
            cmd.args(["-c", o.as_str()]);
        }
        cmd.args(["fetch", "--quiet", "--no-tags", "--no-write-fetch-head", "--filter=blob:none", "origin"]).args(ids);
        let errors = self.dir.join("fetch.err");
        let file = std::fs::File::create(&errors).map_err(|e| format!("cannot write {}: {e}", errors.display()))?;
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(file);
        let mut child = cmd.spawn().map_err(|e| format!("cannot run git: {e}"))?;
        let started = Instant::now();
        let stopped = loop {
            if let Some(status) = child.try_wait().map_err(|e| format!("git fetch: {e}"))? {
                break if status.success() { None } else { Some(String::new()) };
            }
            let why = if bytes_under(&self.repo()) > MAX_FETCH_BYTES {
                Some(format!(
                    "fetching {}'s commits passed {} MB, so loom stopped it and can't answer from them",
                    self.repo_name,
                    MAX_FETCH_BYTES / (1024 * 1024)
                ))
            } else if started.elapsed() > FETCH_DEADLINE {
                Some(format!("fetching {}'s commits took over {}s", self.repo_name, FETCH_DEADLINE.as_secs()))
            } else {
                None
            };
            if let Some(why) = why {
                let _ = child.kill();
                let _ = child.wait();
                break Some(why);
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        match stopped {
            None => Ok(()),
            Some(why) if !why.is_empty() => Err(why),
            Some(_) => {
                let said = std::fs::read_to_string(&errors).unwrap_or_default();
                // git's words for a redirect it was told not to follow.
                let redirected = ["301", "302", "303", "307", "308"]
                    .iter()
                    .any(|c| said.contains(&format!("The requested URL returned error: {c}")))
                    || said.contains("unable to update url base from redirection");
                if redirected {
                    return Err(format!(
                        "GitHub redirects {}: it was renamed or moved. Put its new owner/name in loom.toml's [gh.repos]",
                        self.repo_name
                    ));
                }
                Err(format!("git fetch from GitHub for {}: {}", self.repo_name, said.trim()))
            }
        }
    }

    /// Whether the probe holds commit `sha`: git's clean "missing" (exit 1, nothing said) is a no, anything else
    /// that isn't a yes is an error. Never fetched lazily.
    fn has(&self, sha: &str) -> Result<bool, String> {
        let out = self.run_with(&["cat-file", "-e", sha], READ_DEADLINE, &[("GIT_NO_LAZY_FETCH", "1")])?;
        match out.status.code() {
            Some(0) => Ok(self.git(&["cat-file", "-t", sha], READ_DEADLINE)? == "commit"),
            Some(1) if out.stderr.is_empty() => Ok(false),
            _ => Err(format!("git cat-file -e {sha}: {}", String::from_utf8_lossy(&out.stderr).trim())),
        }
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

/// The bytes of the files under `dir`.
fn bytes_under(dir: &std::path::Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => bytes_under(&e.path()),
            Ok(t) if t.is_file() => e.metadata().map(|m| m.len()).unwrap_or(0),
            _ => 0,
        })
        .sum()
}

fn null_file() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

/// Whether `rev` has `weak` as a proper ancestor in `repo` (`owner/name` or a configured name): a later commit than
/// it, on top of it. False whenever it can't be told yet: a short id, a commit GitHub doesn't have, the same commit.
pub fn follows(r: &dyn Reader, cfg: &Config, repo: &str, weak: &str, rev: &str) -> bool {
    let (weak, rev) = (weak.to_ascii_lowercase(), rev.to_ascii_lowercase());
    if !is_full(&weak) || !is_full(&rev) || weak == rev {
        return false;
    }
    let Some(full) = full_repo(&cfg.gh, repo) else { return false };
    answer(r, cfg, &full, Ask::Follows { weak, rev }).as_deref() == Some("yes")
}

/// The numbered migration files in commit `rev` (in full) of `repo` (`owner/name`), as GitHub holds it. None until
/// it was read.
pub fn numbered_files(r: &dyn Reader, cfg: &Config, repo: &str, rev: &str) -> Option<Vec<String>> {
    let rev = rev.to_ascii_lowercase();
    if !is_full(&rev) {
        return None;
    }
    let list = answer(r, cfg, repo, Ask::Numbered { rev })?;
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
    r: &'a dyn Reader,
    cfg: &'a Config,
    repo: String,
    head: String,
    base: Base,
}

impl<'a> PrCommits<'a> {
    /// None when GitHub's ids for it aren't all known in full.
    pub fn of(r: &'a dyn Reader, cfg: &'a Config, pr: &Pr) -> Option<PrCommits<'a>> {
        let head = pr.head_sha.clone().filter(|h| is_full(h))?.to_ascii_lowercase();
        let open = matches!(pr.state, PrState::Open | PrState::Draft);
        let base = match (&pr.merge_sha, open) {
            (_, true) => Base::Tip(pr.detail.base_sha.clone().filter(|b| is_full(b))?.to_ascii_lowercase()),
            (Some(m), false) if is_full(m) => Base::BeforeMerge(m.to_ascii_lowercase()),
            _ => return None,
        };
        Some(PrCommits { r, cfg, repo: pr.repo.clone(), head, base })
    }

    fn ask(&self, ask: Ask) -> Option<String> {
        answer(self.r, self.cfg, &self.repo, ask)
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

    /// Why GitHub's commits couldn't tell whether a review of `reviewed` (in full) carries, when that question failed
    /// in the last 5 minutes.
    pub fn why_carry_unknown(&self, reviewed: &str) -> Option<String> {
        let reviewed = reviewed.to_ascii_lowercase();
        trouble(&Ask::Carries { head: self.head.clone(), base: self.base.clone(), reviewed }.key(&self.repo))
    }

    /// Why GitHub's commits couldn't give `own_tip`, when that question failed in the last 5 minutes.
    pub fn why_own_tip_unknown(&self) -> Option<String> {
        trouble(&Ask::OwnTip { head: self.head.clone(), base: self.base.clone() }.key(&self.repo))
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

    /// A folder someone made beforehand, holding a planted alternate, is refused rather than used.
    #[test]
    fn a_planted_folder_is_never_used() {
        let dir = std::env::temp_dir().join(format!("loom-heads-planted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("objects/info")).unwrap();
        std::fs::write(dir.join("objects/info/alternates"), "/elsewhere/objects\n").unwrap();
        assert!(new_private_dir(&dir).is_err(), "a folder already there is never taken");
        std::fs::remove_dir_all(&dir).unwrap();
        new_private_dir(&dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
                0o700,
                "only this user enters it"
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A `probes` folder that is a link is refused, and so is a file; a missing one is made, 0700.
    #[cfg(unix)]
    #[test]
    fn the_probes_folder_is_never_a_link() {
        let base = std::env::temp_dir().join(format!("loom-heads-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("elsewhere")).unwrap();
        let link = base.join("git-probes");
        std::os::unix::fs::symlink(base.join("elsewhere"), &link).unwrap();
        assert!(own_folder(&link).is_err(), "a link is refused");
        std::fs::remove_file(&link).unwrap();
        std::fs::write(&link, "").unwrap();
        assert!(own_folder(&link).is_err(), "a file is refused");
        std::fs::remove_file(&link).unwrap();
        own_folder(&link).unwrap();
        own_folder(&link).unwrap();
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A probe left by a crash goes once it is a day old; a fresh one, another name and a link stay.
    #[cfg(unix)]
    #[test]
    fn probes_left_by_a_crash_are_swept() {
        let root = std::env::temp_dir().join(format!("loom-heads-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let (old, fresh, other) = (root.join("a".repeat(32)), root.join("b".repeat(32)), root.join("keep-me"));
        let target = root.join("target");
        for d in [&old, &fresh, &other, &target] {
            std::fs::create_dir_all(d.join("x")).unwrap();
        }
        let linked = root.join("c".repeat(32));
        std::os::unix::fs::symlink(&target, &linked).unwrap();
        let two_days = crate::clock::file_now() - Duration::from_secs(2 * 24 * 60 * 60);
        for d in [&old, &other, &target] {
            std::fs::File::open(d).unwrap().set_modified(two_days).unwrap();
        }
        sweep_old_probes(&root);
        assert!(!old.exists(), "a day-old probe goes");
        assert!(fresh.exists() && other.exists(), "a fresh probe and another folder stay");
        assert!(linked.symlink_metadata().is_ok() && target.join("x").exists(), "a link and what it points at stay");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Only a git in a trusted place is run: a fake `git` first on the caller's PATH never runs, even as the probe
    /// opens and fetches.
    #[cfg(all(unix, feature = "test-fault"))]
    #[test]
    fn a_git_on_the_callers_path_never_runs() {
        use std::os::unix::fs::PermissionsExt;
        if std::env::var_os("LOOM_FAKE_GIT_CHILD").is_some() {
            let cfg = Config::parse(crate::config::BUILT_IN, "test").unwrap();
            let probe = Probe::open(&cfg, "acme/app").expect("the probe opens with the trusted git");
            let head = std::env::var("LOOM_FAKE_GIT_HEAD").unwrap();
            probe.fetch(&[head.as_str()]).expect("the probe fetches with the trusted git");
            assert!(probe.has(&head).unwrap());
            return;
        }
        let Some(real) = trusted_git_here() else { return };
        let base = std::env::temp_dir().join(format!("loom-heads-fake-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (bin, remote, work) = (base.join("bin"), base.join("origin.git"), base.join("work"));
        std::fs::create_dir_all(&bin).unwrap();
        let marker = base.join("fake-git-ran");
        let fake = bin.join("git");
        std::fs::write(&fake, format!("#!/bin/sh\necho \"$@\" >> {}\nexit 1\n", marker.display())).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new(&real).args(args).output().unwrap();
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        run(&["init", "-q", "--bare", remote.to_str().unwrap()]);
        run(&["init", "-q", work.to_str().unwrap()]);
        std::fs::write(work.join("a.txt"), "a").unwrap();
        let w = work.to_str().unwrap();
        run(&["-C", w, "add", "."]);
        run(&["-C", w, "-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "-m", "a"]);
        run(&["-C", w, "push", "-q", remote.to_str().unwrap(), "HEAD:refs/heads/main"]);
        let head = run(&["-C", w, "rev-parse", "HEAD"]);
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "gh::heads::tests::a_git_on_the_callers_path_never_runs", "--nocapture"])
            .env("LOOM_FAKE_GIT_CHILD", "1")
            .env("LOOM_FAKE_GIT_HEAD", &head)
            .env("LOOM_TEST_GIT_REMOTE", &remote)
            .env("PATH", path)
            .output()
            .unwrap();
        let ran = std::fs::read_to_string(&marker).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&base);
        assert!(out.status.success(), "the probe ran: {}", String::from_utf8_lossy(&out.stdout));
        assert!(ran.is_empty(), "the caller's git ran: {ran}");
    }

    /// Only a path root owns all the way up, writable by no one else, is trusted.
    #[cfg(unix)]
    #[test]
    fn only_a_root_owned_git_is_trusted() {
        let mine = std::env::temp_dir().join(format!("loom-heads-mine-{}", std::process::id()));
        std::fs::write(&mine, "").unwrap();
        assert!(!trusted(&mine), "a file of this user's isn't root's");
        std::fs::remove_file(&mine).unwrap();
        assert!(!trusted(std::path::Path::new("/nonexistent/git")));
        let env = std::path::Path::new("/usr/bin/env");
        if std::fs::metadata(env).is_ok_and(|m| std::os::unix::fs::MetadataExt::uid(&m) == 0) {
            assert!(trusted(env), "a root-owned system program is");
        }
    }

    /// Why GitHub's commits couldn't be read is kept for the refusal: here, no test remote to read from.
    #[cfg(feature = "test-fault")]
    #[test]
    fn why_a_question_went_unanswered_is_kept() {
        let cfg = Config::parse(crate::config::BUILT_IN, "test").unwrap();
        let repo = "acme/why-unanswered";
        let ask = Ask::Numbered { rev: "a".repeat(40) };
        assert!(settle(&cfg, repo, std::slice::from_ref(&ask)).is_err());
        let why = trouble(&ask.key(repo));
        assert!(why.as_ref().is_some_and(|t| !t.is_empty() && !t.contains('\n')), "one line: {why:?}");
        let other = Ask::Numbered { rev: "b".repeat(40) };
        assert!(trouble(&other.key(repo)).is_none(), "another question of the same repo has none");
        assert!(trouble(&ask.key("acme/other")).is_none());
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
