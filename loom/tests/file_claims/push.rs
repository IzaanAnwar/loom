//! Merge bypasses (plan r7 §5 with the review's P5, P6, P11): a push or an API write that would land commits on a
//! protected base without loom's merge checks is denied at the agent's PreToolUse; a branch that only stacks other
//! work goes through.

use std::path::Path;

use loom::domain::model::*;
use loom::store::Store;

use super::bench::S1;
use super::hooks::{Bench, denied};
use super::repo::git;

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
            pr(3, "cer-3-x", "desktop-app", PrState::Merged),
            pr(4, "integ", "main", PrState::Open),
            pr(5, "cer-5-y", "integ", PrState::Merged),
            pr(6, "stack-base", "main", PrState::Open),
            pr(7, "stack-top", "stack-base", PrState::Open),
        ],
    );
    let one = b.repo.branch("cer-1-a", "main");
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
        (one.as_path(), "git -c remote.origin.push=refs/heads/cer-1-a:refs/heads/main push origin cer-1-a"),
        (one.as_path(), "gh api -X PATCH repos/acme/acme-app/git/refs/heads/desktop-app -f sha=abc"),
        (one.as_path(), "gh api repos/acme/acme-app/contents/x.md -f branch=desktop-app -f message=m -f content=eA=="),
        (one.as_path(), "gh repo sync acme/acme-app --branch desktop-app"),
        (
            one.as_path(),
            "gh api graphql -f query='mutation { createCommitOnBranch(input: {}) { commit { oid } } }'",
        ),
        (one.as_path(), "curl -X PATCH https://api.github.com/repos/acme/acme-app/git/refs/heads/main -d '{}'"),
    ];
    for (dir, cmd) in denied_forms {
        assert!(refused(&b, dir, cmd), "should be denied: {cmd}");
    }
    let allowed = [
        (one.as_path(), "git push"),
        (one.as_path(), "git push -u origin cer-1-a"),
        (one.as_path(), "git push origin HEAD:stack-base"),
        (one.as_path(), "gh repo sync"),
        (one.as_path(), "git push origin cer-1-a:cer-1-a"),
        // K13: tags alone move no branch, even from a checkout of a protected one.
        (b.repo.root.as_path(), "git push --tags origin"),
        (one.as_path(), "git push origin 'refs/tags/*'"),
    ];
    for (dir, cmd) in allowed {
        assert!(!refused(&b, dir, cmd), "should go through: {cmd}");
    }
}
