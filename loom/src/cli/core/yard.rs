//! `loom yard`: the workshop yard, where agents try their own ideas on local-only `yard/<name>/<slug>` branches;
//! `loom law`: the owner's standing grants over one kind of ask.

use clap::Subcommand;
use serde_json::json;

use crate::cli::app::{App, Out};
use crate::domain::model::Source;
use crate::domain::ops::{law, yard};
use crate::error::{Error, Result};

#[derive(Debug, Subcommand)]
pub enum YardCmd {
    /// Open a plot for this agent's idea: a `yard/<your name>/<slug>` branch that never leaves this machine.
    Open {
        slug: String,
        /// What the idea is, in a line.
        #[arg(long)]
        why: String,
        /// The repo (a `[gh.repos]` name); this checkout's by default.
        #[arg(long)]
        repo: Option<String>,
    },
    /// Close a plot: its branch is kept locally, never pushed.
    Close { plot: String },
    /// The owner takes a plot's idea on as an item, built on a normal branch.
    Promote {
        plot: String,
        #[arg(long)]
        work: String,
    },
    /// The yard's plots and what it may still spend.
    List,
}

pub fn run(app: &mut App, cmd: Option<YardCmd>) -> Result<Out> {
    let plot = match cmd.unwrap_or(YardCmd::List) {
        YardCmd::Open { slug, why, repo } => {
            let here = std::env::current_dir().ok().map(|d| d.to_string_lossy().to_string());
            let repo = repo
                .or_else(|| here.as_deref().and_then(|h| app.cfg.gh.repo_for_path(h)))
                .ok_or_else(|| Error::usage("which repo? `--repo <name>` (a [gh.repos] name)"))?;
            let plot = app.write(Source::Cli, |tx, ctx| yard::open(tx, ctx, &repo, &slug, &why))?;
            // The hook goes in the plot's repo: this checkout when it is that repo's, else the repo's clone.
            let in_here = here.as_deref().and_then(|h| app.cfg.gh.repo_for_path(h)).is_some_and(|r| r == plot.repo);
            let checkout = match here.filter(|_| in_here) {
                Some(h) => Ok(std::path::PathBuf::from(h)),
                None => app.cfg.gh.clone_dir(&plot.repo).map_err(|e| e.message),
            };
            let fence = match checkout.and_then(|d| fence(&d)) {
                Ok(path) => format!("A pre-push hook at {} refuses yard refs too.", path.display()),
                Err(why) => format!("No pre-push hook was added ({why}); loom's push guard still refuses yard refs."),
            };
            let text = format!(
                "{}: plot open on {} in {}. `git switch -c {}` there; it stays on this machine and closes after \
                 72h. {fence}",
                plot.id, plot.branch, plot.repo, plot.branch
            );
            return Out::new(&plot_json(&plot), text);
        }
        YardCmd::Close { plot } => app.write(Source::Cli, |tx, ctx| yard::close(tx, ctx, &plot))?,
        YardCmd::Promote { plot, work } => app.write(Source::Cli, |tx, ctx| yard::promote(tx, ctx, &plot, &work))?,
        YardCmd::List => {
            let (plots, spent) = app.read(|r, ctx| Ok((yard::plots(r, ctx.now)?, yard::spent_pct(r, ctx.now)?)))?;
            let mut lines = vec![format!(
                "The yard: {} of {} builder slot, {spent}% of {}% of the day's run time; plots close after 72h.",
                plots.values().filter(|p| p.state == yard::PlotState::Open).count(),
                yard::SLOTS,
                yard::BUDGET_PCT
            )];
            for p in plots.values() {
                lines.push(format!("{}  {}  {}  {}  {}", p.id, p.state.as_str(), p.branch, p.by, p.why));
            }
            let rows: Vec<_> = plots.values().map(plot_json).collect();
            return Out::new(&json!({"plots": rows, "spent_pct": spent}), lines.join("\n"));
        }
    };
    let text = match plot.state {
        yard::PlotState::Open => format!(
            "{}: plot open on {} in {}. `git switch -c {}` there; it stays on this machine and closes after 72h.",
            plot.id, plot.branch, plot.repo, plot.branch
        ),
        state => format!("{}: {} ({})", plot.id, state.as_str(), plot.branch),
    };
    Out::new(&plot_json(&plot), text)
}

fn plot_json(p: &yard::Plot) -> serde_json::Value {
    json!({"id": p.id, "repo": p.repo, "branch": p.branch, "by": p.by, "why": p.why, "state": p.state.as_str(),
        "opened_at": p.opened_at, "expires_at": p.expires_at, "work": p.work})
}

#[derive(Debug, Subcommand)]
pub enum LawCmd {
    /// The laws, their uses and the revoked ones.
    List,
    /// Make a kind of ask a law (`config:gh.repos@<owner>` or `config:guard.min_disk_gb`): a critical act, so your system check every time. Prod, money,
    /// secrets, deletes and legal matters never become laws.
    Make {
        kind: String,
        /// Open asks of that kind the law answers now.
        #[arg(long = "answers")]
        answers: Vec<String>,
    },
    /// Revoke a law: the next ask of its kind asks you again.
    Revoke { law: String },
}

pub fn law(app: &mut App, cmd: Option<LawCmd>) -> Result<Out> {
    let one = match cmd.unwrap_or(LawCmd::List) {
        LawCmd::Make { kind, answers } => app.write(Source::Cli, |tx, ctx| law::make(tx, ctx, &kind, &answers))?,
        LawCmd::Revoke { law: id } => app.write(Source::Cli, |tx, ctx| law::revoke(tx, ctx, &id))?,
        LawCmd::List => {
            let laws = app.read(|r, _| law::all(r))?;
            let lines: Vec<String> = laws.iter().map(line).collect();
            let text = if lines.is_empty() { "No laws: every ask asks you.".to_string() } else { lines.join("\n") };
            return Out::new(&laws.iter().map(law_json).collect::<Vec<_>>(), text);
        }
    };
    Out::new(&law_json(&one), line(&one))
}

fn line(l: &law::Law) -> String {
    let state = match l.revoked_at {
        Some(_) => "revoked".to_string(),
        None => format!("{} use{}", l.uses, if l.uses == 1 { "" } else { "s" }),
    };
    format!("{}  {}  {} ({state})", l.id, l.kind.as_string(), l.label)
}

fn law_json(l: &law::Law) -> serde_json::Value {
    json!({"id": l.id, "kind": l.kind.as_string(), "label": l.label, "made_at": l.made_at, "uses": l.uses,
        "last_used": l.last_used, "revoked_at": l.revoked_at})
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
pub fn fence(dir: &std::path::Path) -> std::result::Result<std::path::PathBuf, String> {
    let io = crate::gh::cmd::GitIo { isolated: true, ..Default::default() };
    let git = |args: &[&str]| crate::gh::cmd::git_with(dir, args, &io).map_err(|e| e.to_string());
    let set = git(&["config", "--get", "core.hooksPath"])?;
    if set.status.success() {
        let to = String::from_utf8_lossy(&set.stdout).trim().to_string();
        return Err(format!("core.hooksPath is set ({to}), so the repo's hooks are its own"));
    }
    let out = git(&["rev-parse", "--path-format=absolute", "--git-path", "hooks"])?;
    if !out.status.success() {
        return Err("not a git checkout".into());
    }
    let hooks = std::path::PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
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
    use std::path::Path;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) -> std::process::Output {
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .unwrap()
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
