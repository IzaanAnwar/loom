//! Merge bypasses (plan r7 §5 with the review's P5, P6, P11): a push or an API write that would land commits on a
//! protected base without loom's merge checks is denied at the agent's PreToolUse; a branch that only stacks other
//! work goes through.

use std::path::Path;

use loom::domain::model::*;
use loom::store::Store;

use super::bench::S1;
use super::hooks::{Bench, denied};
use super::repo::{commit, git, with_line, write};

/// A synced PR of acme/acme-app from `head` into `base`.
fn pr(n: u32, head: &str, base: &str, state: PrState) -> Pr {
    let t = |s: &str| s.parse().unwrap();
    Pr {
        also_work: vec![],
        url: format!("https://github.com/acme/acme-app/pull/{n}"),
        repo: "acme/acme-app".into(),
        number: n.into(),
        author_id: None,
        branch: Some(head.into()),
        base: Some(base.into()),
        work_id: None,
        title: Some(format!("PR {n}")),
        state,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Pending,
        checks: serde_json::Value::Array(vec![]),
        head_sha: None,
        merge_sha: None,
        opened_at: Some(t("2026-11-01T09:00:00Z")),
        merged_at: (state == PrState::Merged).then(|| t("2026-11-02T09:00:00Z")),
        synced_at: t("2026-11-05T09:00:00Z"),
        detail: PrDetail::default(),
    }
}

fn seed(b: &Bench, prs: &[Pr]) {
    let mut db = loom::store::Db::open(&b.dir.join("data/loom.db")).unwrap();
    db.write(|tx| {
        for p in prs {
            tx.upsert_pr(p)?;
        }
        Ok(())
    })
    .unwrap();
}

fn refused(b: &Bench, dir: &Path, command: &str) -> bool {
    denied(&b.pre(S1, dir, command).1).is_some()
}

/// T30 (R10, P5, P6, P11): every way to put commits on a protected base is denied; ordinary pushes are not.
#[test]
fn pushes_and_api_writes_to_a_protected_base_are_denied() {
    let b = Bench::new("push-protected");
    let cfg = b.dir.join("data/loom.toml");
    let mut text = std::fs::read_to_string(&cfg).unwrap();
    text.push_str("\n[merge]\nprotected_branches = { \"acme/acme-app\" = [\"release-train\"] }\n");
    std::fs::write(&cfg, text).unwrap();
    seed(
        &b,
        &[
            pr(3, "item-3-x", "desktop-app", PrState::Merged),
            pr(4, "integ", "main", PrState::Open),
            pr(5, "item-5-y", "integ", PrState::Merged),
            pr(6, "stack-base", "main", PrState::Open),
            pr(7, "stack-top", "stack-base", PrState::Open),
        ],
    );
    let one = b.repo.branch("item-1-a", "main");
    let feat = b.repo.branch("feat", "main");
    git(&feat, &["config", "branch.feat.remote", "origin"]);
    git(&feat, &["config", "branch.feat.merge", "refs/heads/desktop-app"]);
    let denied_forms = [
        (one.as_path(), "git push origin @:main"),
        (b.repo.root.as_path(), "git push origin @"),
        (one.as_path(), "git -c push.default=matching push"),
        (one.as_path(), "git push origin HEAD:desktop-app"),
        (one.as_path(), "git push origin HEAD:release-train"),
        (one.as_path(), "git push origin x:refs/heads/main"),
        (one.as_path(), "git push --all origin"),
        (one.as_path(), "git push --mirror origin"),
        (one.as_path(), "git push origin HEAD:integ"),
        (feat.as_path(), "git -c push.default=upstream push origin feat"),
        (one.as_path(), "git -c remote.origin.push=refs/heads/item-1-a:refs/heads/main push origin item-1-a"),
        (one.as_path(), "gh api -X PATCH repos/acme/acme-app/git/refs/heads/desktop-app -f sha=abc"),
        (one.as_path(), "gh api repos/acme/acme-app/contents/x.md -f branch=desktop-app -f message=m -f content=eA=="),
        (one.as_path(), "gh repo sync acme/acme-app --branch desktop-app"),
        (one.as_path(), "gh api graphql -f query='mutation { createCommitOnBranch(input: {}) { commit { oid } } }'"),
        (one.as_path(), "curl -X PATCH https://api.github.com/repos/acme/acme-app/git/refs/heads/main -d '{}'"),
        // The repo's pre-push checks are never skipped, in any repo, however the flag is shortened.
        (one.as_path(), "git push --no-veri origin item-1-a"),
        (one.as_path(), "git -c core.hooksPath=/dev/null push origin item-1-a"),
    ];
    for (dir, cmd) in denied_forms {
        assert!(refused(&b, dir, cmd), "should be denied: {cmd}");
    }
    let allowed = [
        (one.as_path(), "git push"),
        (one.as_path(), "git push -u origin item-1-a"),
        (one.as_path(), "git push origin HEAD:stack-base"),
        (one.as_path(), "gh repo sync"),
        (one.as_path(), "git push origin item-1-a:item-1-a"),
        // K13: tags alone move no branch, even from a checkout of a protected one.
        (b.repo.root.as_path(), "git push --tags origin"),
        (one.as_path(), "git push origin 'refs/tags/*'"),
    ];
    for (dir, cmd) in allowed {
        assert!(!refused(&b, dir, cmd), "should go through: {cmd}");
    }
}

/// The push guard's early warning: in a repo with yard branches an agent pushes in one plain shape only, naming a
/// branch that isn't yard, and every other form is refused before git runs; nothing the agent wrote runs.
#[test]
fn a_yard_branch_is_never_pushed() {
    let b = Bench::new("push-yard");
    let other = b.dir.join("other.git");
    git(&b.dir, &["init", "-q", "--bare", other.to_str().unwrap()]);
    let one = b.repo.branch("item-1-a", "main");
    git(&one, &["branch", "yard/mika/faster-replay"]);
    git(&one, &["remote", "add", "elsewhere", other.to_str().unwrap()]);
    let plot = b.repo.branch("plot", "main");
    git(&plot, &["checkout", "-q", "-b", "yard/mika/try-it"]);
    write(&plot, &with_line(&plot, 3, "an idea"));
    commit(&plot, "an idea");
    git(&plot, &["tag", "v9.9.9"]);
    let sha = git(&plot, &["rev-parse", "HEAD"]).trim().to_string();
    let repo_git = b.repo.root.join(".git");
    let allowed = [
        "git push -u origin item-1-a",
        "git push --set-upstream elsewhere item-1-a",
        "git push --force-with-lease origin item-1-a:item-1-a",
        "git push --force-with-lease=item-1-a origin item-1-a",
        "git -C . push origin item-1-a",
        "git push -u origin HEAD",
        "cd ~/nowhere && git push elsewhere item-1-a",
    ];
    for cmd in allowed {
        assert!(!refused(&b, &one, cmd), "the plain shape goes through: {cmd}");
    }
    let marker = b.dir.join("ran");
    let receive_pack = format!("git push --receive-pack='touch {}' elsewhere item-1-a", marker.display());
    let by_dir = format!("git --git-dir={} push elsewhere yard/mika/try-it", repo_git.display());
    let by_env = format!("GIT_DIR={} git push elsewhere yard/mika/try-it", repo_git.display());
    let by_export = format!("export GIT_DIR={}; git push elsewhere yard/mika/try-it", repo_git.display());
    let by_sha = format!("git push elsewhere {sha}:refs/heads/copy");
    let dir_flag = format!("git --git-dir={} push elsewhere item-1-a", repo_git.display());
    let refused_forms = [
        // A plot's checkout pushes nothing, whatever it names.
        (plot.as_path(), "git push".to_string()),
        (plot.as_path(), "git push -u elsewhere HEAD".into()),
        (plot.as_path(), "git push elsewhere HEAD~0:refs/heads/copy".into()),
        (plot.as_path(), "git branch -m yard/mika/try-it renamed && git push elsewhere renamed".into()),
        (plot.as_path(), "git push --tags origin".into()),
        (plot.as_path(), "git push elsewhere item-1-a".into()),
        // Copies of yard commits under other names.
        (one.as_path(), by_sha),
        (one.as_path(), "git push elsewhere heads/yard/mika/faster-replay~0:refs/heads/copy".into()),
        (one.as_path(), "git push elsewhere yard/mika/faster-replay^{commit}:refs/heads/copy".into()),
        (one.as_path(), "git push elsewhere v9.9.9".into()),
        (one.as_path(), "git push elsewhere item-1-a@{1}:refs/heads/copy".into()),
        // Another repo's git dir, by flag, env or export.
        (b.dir.as_path(), by_dir),
        (b.dir.as_path(), by_env),
        (b.dir.as_path(), by_export),
        (b.dir.as_path(), dir_flag),
        (one.as_path(), "GIT_WORK_TREE=. git push elsewhere item-1-a".into()),
        // Aliases, configured or inline, and the other ways to push.
        (one.as_path(), "git -c alias.p=push p elsewhere yard/mika/faster-replay".into()),
        (one.as_path(), "git -c 'alias.p=!git push' p elsewhere item-1-a".into()),
        (one.as_path(), "git send-pack elsewhere yard/mika/faster-replay".into()),
        // Hooks switched off, however it is spelled.
        (one.as_path(), "git push --no-verify origin item-1-a".into()),
        (one.as_path(), "git push --no-veri origin item-1-a".into()),
        (one.as_path(), "git -c core.hooksPath=/dev/null push origin item-1-a".into()),
        (one.as_path(), "git push -n origin item-1-a".into()),
        (one.as_path(), receive_pack),
        // Yard branches by any name, and every multi-ref form.
        (one.as_path(), "git push origin yard/mika/faster-replay".into()),
        (one.as_path(), "git push origin HEAD:yard/mika/faster-replay".into()),
        (one.as_path(), "git push elsewhere YARD/mika/faster-replay".into()),
        (one.as_path(), "git push elsewhere heads/yard/mika/faster-replay".into()),
        (one.as_path(), "git push elsewhere item-1-a item-1-b".into()),
        (one.as_path(), "git push elsewhere 'refs/heads/*:refs/heads/*'".into()),
        (one.as_path(), "git push elsewhere '+item-1-a'".into()),
        (one.as_path(), "git push --all elsewhere".into()),
        (one.as_path(), "git push --mirror elsewhere".into()),
        (one.as_path(), "git push --tags origin".into()),
        (one.as_path(), "git -c 'remote.elsewhere.push=refs/heads/*:refs/heads/*' push elsewhere".into()),
        (one.as_path(), "git push elsewhere".into()),
        // Compound commands, folders the guard expands, and repos it can't read with a yard ref named.
        (one.as_path(), "{ git push elsewhere yard/mika/faster-replay; }".into()),
        (one.as_path(), "if ! git push elsewhere item-1-a item-1-b; then :; fi".into()),
        (one.as_path(), "f() { git push elsewhere; }; f".into()),
        (one.as_path(), "for x in 1; do git push elsewhere; done".into()),
        (one.as_path(), "git -C \"$PWD\" push elsewhere yard/mika/faster-replay".into()),
        (b.dir.as_path(), format!("pushd {} && git push elsewhere", one.display())),
        (b.dir.as_path(), format!("git --git-dir={}/.git push elsewhere item-1-a", plot.display())),
        (b.dir.as_path(), format!("GIT_DIR={}; export GIT_DIR; git push elsewhere yard/x", repo_git.display())),
        (b.dir.as_path(), "cd ~/nowhere && git push elsewhere yard/mika/x".into()),
        (b.dir.as_path(), "cd $HOME/nowhere && git push elsewhere yard/mika/x".into()),
    ];
    for (dir, cmd) in &refused_forms {
        assert!(refused(&b, dir, cmd), "should be refused: {cmd}");
    }
    let out = b.pre(S1, &one, "git push --mirror elsewhere").1;
    let says = denied(&out).unwrap_or_default();
    assert!(says.contains("git push [-u|--set-upstream]"), "the refusal names the allowed shape: {says}");
    assert!(!marker.exists(), "nothing the agent wrote ran");

    // A configured alias is read from git config, never run.
    git(&one, &["config", "alias.p", "push"]);
    assert!(refused(&b, &one, "git p elsewhere yard/mika/faster-replay"), "a configured alias is a push");
    git(&one, &["config", "alias.ship", "!git push"]);
    assert!(refused(&b, &one, "git ship"), "a shell alias may push");
    git(&one, &["config", "alias.st", "status"]);
    assert!(!refused(&b, &one, "git st"), "an alias that isn't a push is left alone");
}
