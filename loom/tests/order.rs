//! CER-242: `work order --after` holds an item until another merges, shown on both, and clears.

mod common;

use common::*;
use loom::domain::model::*;
use loom::domain::ops;
use loom::store::Store;

#[test]
fn an_item_ordered_after_another_waits_until_it_is_out_of_the_way() {
    let mut env = Env::new("order-after");
    let first = env.work("Schema v16");
    let then = env.work("Schema v17");
    let w = env.as_(&human(), |tx, ctx| ops::work::order(tx, ctx, &then, Some(&first)));
    assert_eq!(w.blocked_reasons, vec![BlockReason::After { work_id: first.clone(), stage: Stage::Planned }]);
    assert_eq!(w.blocked_reasons[0].text(), format!("after {first} merges (planned)"));
    let shown = env.db.read(|r| ops::work::show(r, &first)).unwrap();
    assert_eq!(shown.blocks.iter().map(|b| b.id.as_str()).collect::<Vec<_>>(), vec![then.as_str()], "shown on both");

    let err = env.try_as(&human(), Source::Cli, |tx, ctx| ops::work::order(tx, ctx, &first, Some(&then))).unwrap_err();
    assert_eq!(err.exit, 2, "a cycle");

    env.as_(&human(), |tx, ctx| ops::work::cancel(tx, ctx, &first, "folded into v17"));
    assert!(!env.state(&then).blocked, "a cancelled item no longer holds it");

    let other = env.work("Schema v18");
    env.as_(&human(), |tx, ctx| ops::work::order(tx, ctx, &then, Some(&other)));
    assert!(env.state(&then).blocked);
    let w = env.as_(&human(), |tx, ctx| ops::work::order(tx, ctx, &then, None));
    assert!(!w.blocked && w.blocked_reasons.is_empty(), "--clear: {:?}", w.blocked_reasons);
    assert!(env.db.read(|r| r.deps(&then)).unwrap().is_empty());
}

#[test]
fn build_dependencies_do_not_require_a_prod_release() {
    let mut env = Env::new("build-dependency-rollout");
    let dependency = env.work("Build shared types");
    let work = env.work_with(loom::domain::input::WorkCreate {
        title: "Use shared types".into(),
        blocked_by: vec![dependency.clone()],
        body_md: format!("Deploy after: {}", "acme-app#42"),
        ..Default::default()
    });
    let deps = env.as_(&human(), |tx, ctx| {
        let facts = ops::proof::Facts::read(tx, ctx.cfg)?;
        let work = tx.work(&work)?.unwrap();
        ops::proof::deps(tx, ctx.cfg, &facts, &work)
    });
    assert_eq!(deps.len(), 1);
    assert_eq!(deps[0].label, "acme-app#42");
}
