//! A yard plot on disk: a local clone of the repo (its objects hardlinked, never borrowed), with no remote, no
//! credential helper and every transport refused, so git itself won't send its branch anywhere by any ordinary
//! spelling of a push. The pre-push hook is a second line for a plot someone gave a remote and a transport back.

use std::path::{Path, PathBuf};

use crate::domain::ops::file_claim::reflog::Files;
use crate::gh::cmd::{GitIo, git_with};

/// Where every push from a plot goes: a path under `/dev/null`, which is never a repository.
const NOWHERE: &str = "file:///dev/null/yard-work-stays-on-this-machine/";
/// The remote a bare `git push` would use: none by that name exists, and its URL is rewritten to `NOWHERE`.
const NO_REMOTE: &str = "yard-work-stays-on-this-machine";

/// The checkout a plot is cloned from: the repo's main checkout, and the commit the plot starts at.
#[derive(Debug)]
pub struct Source {
    pub main: PathBuf,
    pub base: String,
}

impl Source {
    /// The repo of the checkout at `dir`: its main checkout (a worktree's too) and its HEAD commit.
    pub fn of(dir: &Path) -> Result<Source, String> {
        let files = Files::of(dir).ok_or_else(|| format!("{} is not a git checkout", dir.display()))?;
        let main = match files.common.file_name() {
            Some(n) if n == ".git" => files.common.parent().map(Path::to_path_buf),
            _ => None,
        };
        let main = main.ok_or_else(|| format!("{} has no main checkout to clone", dir.display()))?;
        let base = files.head().sha.ok_or_else(|| format!("{} has no commit yet", dir.display()))?;
        Ok(Source { main, base })
    }

    /// A plot's folder, beside the main checkout: `<checkout>.yard/<name>-<slug>`.
    pub fn plot_dir(&self, branch: &str) -> PathBuf {
        let name = self.main.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let leaf = branch.trim_start_matches(crate::domain::ops::yard::PREFIX).replace('/', "-");
        self.main.with_file_name(format!("{name}.yard")).join(leaf)
    }
}

/// Makes the plot at `dir` on `branch`; on any failure nothing is left there.
pub fn make(src: &Source, dir: &Path, branch: &str) -> Result<(), String> {
    if std::fs::symlink_metadata(dir).is_ok() {
        return Err(format!("{} is already there", dir.display()));
    }
    let parent = dir.parent().ok_or("a plot needs a parent folder")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let (from, to) = (src.main.to_string_lossy(), dir.to_string_lossy());
    // A plain local clone hardlinks the objects: the plot owns them, so the repo's gc never takes its base.
    git(parent, &["clone", "--quiet", "--no-checkout", &from, &to])?;
    fence_off(dir, &src.base, branch).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(dir);
    })
}

fn fence_off(dir: &Path, base: &str, branch: &str) -> Result<(), String> {
    for remote in git(dir, &["remote"])?.lines() {
        git(dir, &["remote", "remove", remote])?;
    }
    let nowhere = format!("url.{NOWHERE}.pushInsteadOf");
    for (key, value) in [
        ("remote.pushDefault", NO_REMOTE),
        (nowhere.as_str(), ""),
        ("protocol.allow", "never"),
        // An empty helper clears the ones from the user's config: a plot has no credential helper.
        ("credential.helper", ""),
    ] {
        git(dir, &["config", key, value])?;
    }
    git(dir, &["switch", "--quiet", "--create", branch, base])?;
    match git(dir, &["remote"])?.trim() {
        "" => Ok(()),
        left => Err(format!("the plot still has a remote ({left})")),
    }
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let io = GitIo { isolated: true, ..Default::default() };
    let out = git_with(dir, args, &io).map_err(|e| e.to_string())?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("git {}: {why}", args.first().copied().unwrap_or_default()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The first line of loom's pre-push hook, so it is known again and never written over someone else's.
const FENCE_MARK: &str = "# loom: yard work stays on this machine.";

/// The pre-push hook: git hands it every ref it will write, however the push was spelled.
const FENCE: &str = r#"#!/bin/sh
# loom: yard work stays on this machine.
while read local_ref local_sha remote_ref remote_sha; do
  case "$local_ref $remote_ref" in
    *refs/heads/yard/*)
      echo "loom: $local_ref is yard work: it stays on this machine (loom yard promote takes an idea on)" >&2
      exit 1 ;;
  esac
  case "$local_sha" in *[!0]*) ;; *) continue ;; esac
  commit=$(git rev-parse --verify --quiet "$local_sha^{commit}") || continue
  holders=$(git for-each-ref --contains "$commit" --format='%(refname)' refs/heads refs/remotes)
  if [ -n "$holders" ] && ! printf '%s\n' "$holders" | grep -qv '^refs/heads/yard/'; then
    echo "loom: $remote_ref would carry commits only yard branches hold: they stay on this machine" >&2
    exit 1
  fi
done
exit 0
"#;

/// Installs loom's pre-push hook where git reads the hooks of the checkout at `dir`. It writes only where nothing
/// is: never over a file, a link or anything it can't read, and never when `core.hooksPath` names the hooks.
pub fn fence(dir: &Path) -> Result<PathBuf, String> {
    let io = GitIo { isolated: true, ..Default::default() };
    let git = |args: &[&str]| git_with(dir, args, &io).map_err(|e| e.to_string());
    let set = git(&["config", "--get", "core.hooksPath"])?;
    if set.status.success() {
        let to = String::from_utf8_lossy(&set.stdout).trim().to_string();
        return Err(format!("core.hooksPath is set ({to}), so the repo's hooks are its own"));
    }
    let out = git(&["rev-parse", "--path-format=absolute", "--git-path", "hooks"])?;
    if !out.status.success() {
        return Err("not a git checkout".into());
    }
    let hooks = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let path = hooks.join("pre-push");
    match std::fs::symlink_metadata(&path) {
        Ok(m) if m.is_file() && std::fs::read_to_string(&path).is_ok_and(|t| t.contains(FENCE_MARK)) => {
            return Ok(path);
        }
        Ok(_) => return Err(format!("{} is already there", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{} can't be read ({e})", path.display())),
    }
    std::fs::create_dir_all(&hooks).map_err(|e| e.to_string())?;
    // `create_new` never follows a link or replaces what appeared since the check.
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| e.to_string())?;
    std::io::Write::write_all(&mut file, FENCE.as_bytes()).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) -> std::process::Output {
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .unwrap()
    }

    #[cfg(unix)]
    fn repo_with_remote(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("loom-yard-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let (main, bare) = (root.join("app"), root.join("bare.git"));
        std::fs::create_dir_all(&main).unwrap();
        assert!(git(&root, &["init", "-q", "--bare", bare.to_str().unwrap()]).status.success());
        git(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join("a"), "a").unwrap();
        git(&main, &["add", "."]);
        git(&main, &["commit", "-q", "-m", "base"]);
        git(&main, &["remote", "add", "origin", bare.to_str().unwrap()]);
        assert!(git(&main, &["push", "-q", "origin", "main"]).status.success());
        (root, main, bare)
    }

    /// No push leaves a plot, by any spelling, even with hooks off or a remote added back: git itself refuses.
    #[cfg(unix)] // git refuses the \\?\ paths canonicalize gives on Windows
    #[test]
    fn a_plot_has_no_way_out() {
        let (root, main, bare) = repo_with_remote("plot");
        let src = super::Source::of(&main).unwrap();
        let dir = src.plot_dir("yard/mika/try-it");
        assert_eq!(dir, root.join("app.yard/mika-try-it"));
        super::make(&src, &dir, "yard/mika/try-it").unwrap();
        assert_eq!(String::from_utf8_lossy(&git(&dir, &["remote"]).stdout).trim(), "", "a plot has no remote");
        assert!(!dir.join(".git/objects/info/alternates").exists(), "it owns its objects");
        let helper = git(&dir, &["config", "--local", "--get-all", "credential.helper"]);
        assert!(helper.status.success(), "the plot sets its own credential helper");
        assert_eq!(String::from_utf8_lossy(&helper.stdout).trim(), "", "an empty one, clearing the user's");
        std::fs::write(dir.join("b"), "b").unwrap();
        git(&dir, &["add", "."]);
        assert!(git(&dir, &["commit", "-q", "-m", "idea"]).status.success());
        let to = bare.to_str().unwrap();
        let url = format!("file://{to}");
        let attempts: Vec<Vec<&str>> = vec![
            vec!["push"],
            vec!["push", "--all"],
            vec!["push", "--mirror"],
            vec!["-c", "alias.p=push", "-c", "core.hooksPath=/dev/null", "p", to, "yard/mika/try-it"],
            vec!["-c", "core.hooksPath=/dev/null", "push", &url, "yard/mika/try-it"],
            vec!["-c", "core.hooksPath=/dev/null", "push", "https://github.com/x/y", "yard/mika/try-it"],
            vec!["send-pack", to, "refs/heads/yard/mika/try-it"],
        ];
        for args in &attempts {
            assert!(!git(&dir, args).status.success(), "{args:?} went through");
        }
        git(&dir, &["remote", "add", "origin", to]);
        let back = ["-c", "core.hooksPath=/dev/null", "push", "origin", "yard/mika/try-it"];
        assert!(!git(&dir, &back).status.success(), "a remote added back still goes nowhere");
        let listed = git(&bare, &["for-each-ref", "--format=%(refname)"]);
        assert_eq!(String::from_utf8_lossy(&listed.stdout).trim(), "refs/heads/main", "nothing of the yard left");
        let again = super::make(&src, &dir, "yard/mika/try-it").unwrap_err();
        assert!(again.contains("already there"), "{again}");
        let bad = super::Source { base: "0".repeat(40), ..src };
        let gone = root.join("app.yard/mika-bad");
        assert!(super::make(&bad, &gone, "yard/mika/bad").is_err());
        assert!(!gone.exists(), "a failed plot leaves nothing");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A plot keeps its base after the repo deletes the branch it came from and collects its garbage.
    #[cfg(unix)] // git refuses the \\?\ paths canonicalize gives on Windows
    #[test]
    fn a_plot_outlives_its_base_branch() {
        let (root, main, _) = repo_with_remote("gc");
        git(&main, &["switch", "-q", "-c", "feat"]);
        std::fs::write(main.join("f"), "f").unwrap();
        git(&main, &["add", "."]);
        git(&main, &["commit", "-q", "-m", "feat"]);
        let base = String::from_utf8_lossy(&git(&main, &["rev-parse", "HEAD"]).stdout).trim().to_string();
        git(&main, &["switch", "-q", "main"]);
        let src = super::Source { main: main.clone(), base };
        let dir = src.plot_dir("yard/mika/gc");
        super::make(&src, &dir, "yard/mika/gc").unwrap();
        assert!(git(&main, &["branch", "-q", "-D", "feat"]).status.success());
        git(&main, &["reflog", "expire", "--expire=now", "--expire-unreachable=now", "--all"]);
        assert!(git(&main, &["gc", "-q", "--prune=now"]).status.success());
        assert!(git(&dir, &["fsck", "--full"]).status.success(), "the plot's objects are whole");
        assert!(git(&dir, &["log", "-q", "--oneline", "yard/mika/gc"]).status.success());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_pre_push_hook_refuses_yard_refs_however_they_are_pushed() {
        let root = std::env::temp_dir().join(format!("loom-yard-fence-{:?}", std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        let (repo, bare) = (root.join("repo"), root.join("bare.git"));
        std::fs::create_dir_all(&repo).unwrap();
        assert!(git(&root, &["init", "-q", "--bare", bare.to_str().unwrap()]).status.success());
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a"), "a").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "base"]);
        git(&repo, &["remote", "add", "elsewhere", bare.to_str().unwrap()]);
        git(&repo, &["switch", "-q", "-c", "yard/mika/try"]);
        std::fs::write(repo.join("b"), "b").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "idea"]);
        git(&repo, &["tag", "v9.9.9"]);
        git(&repo, &["switch", "-q", "main"]);
        assert!(super::fence(&repo).is_ok());
        assert!(super::fence(&repo).is_ok(), "loom's own hook is kept");
        for args in [
            &["push", "elsewhere", "heads/yard/mika/try"][..],
            &["push", "elsewhere", "refs/heads/*:refs/heads/*"],
            &["-c", "remote.elsewhere.push=refs/heads/*:refs/heads/*", "push", "elsewhere"],
            &["push", "--tags", "elsewhere"],
            &["push", "--mirror", "elsewhere"],
            &["push", "elsewhere", "yard/mika/try~0:refs/heads/copy"],
            &["push", "elsewhere", "v9.9.9^{commit}:refs/heads/copy"],
        ] {
            let out = git(&repo, args);
            assert!(!out.status.success(), "{args:?} went through");
            assert!(String::from_utf8_lossy(&out.stderr).contains("loom:"), "{args:?}");
        }
        assert!(git(&repo, &["push", "elsewhere", "main"]).status.success(), "a normal branch goes");
        let listed = git(&bare, &["for-each-ref", "--format=%(refname)"]);
        assert_eq!(String::from_utf8_lossy(&listed.stdout).trim(), "refs/heads/main", "nothing of the yard left");
        let hook = repo.join(".git/hooks/pre-push");
        let target = root.join("tool");
        std::fs::write(&target, [0xffu8, 0xfe, 0]).unwrap();
        type Case<'a> = (&'a str, Box<dyn Fn() + 'a>);
        let mut cases: Vec<Case> = vec![
            ("a hook of the repo's own", Box::new(|| std::fs::write(&hook, "#!/bin/sh\nexit 0\n").unwrap())),
            ("a hook that isn't text", Box::new(|| std::fs::write(&hook, [0xffu8, 0xfe]).unwrap())),
        ];
        #[cfg(unix)]
        {
            cases.push(("a link to a program", Box::new(|| std::os::unix::fs::symlink(&target, &hook).unwrap())));
            cases.push(("a dangling link", Box::new(|| std::os::unix::fs::symlink(root.join("gone"), &hook).unwrap())));
        }
        for (what, make) in &cases {
            let _ = std::fs::remove_file(&hook);
            make();
            let why = super::fence(&repo).unwrap_err();
            assert!(why.contains("is already there"), "{what} is never written over: {why}");
        }
        assert_eq!(std::fs::read(&target).unwrap(), [0xffu8, 0xfe, 0], "a link's target is untouched");
        assert!(!root.join("gone").exists(), "a dangling link's target is never made");
        let _ = std::fs::remove_file(&hook);
        git(&repo, &["config", "core.hooksPath", ".husky"]);
        let why = super::fence(&repo).unwrap_err();
        assert!(why.contains("core.hooksPath"), "{why}");
        assert!(!repo.join(".husky/pre-push").exists() && !hook.exists(), "nothing written under a hooks path");
        let _ = std::fs::remove_dir_all(&root);
    }
}
