//! Sessions don't collide. The builder queue, topic claims, reservations, file overlaps, processes and the
//! machine guard, through the ops and through the binary's hooks.

mod common;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use common::started::Start;
use common::*;
/// Every value set, for a made-up company (the built-in defaults are neutral).
const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");

use loom::domain::event::ty;
use loom::domain::input::RunStart;
use loom::domain::model::*;
use loom::domain::ops::queue::{Admit, Spawn};
use loom::domain::ops::{self, Ctx};
use loom::store::{HoldQuery, Reader, RunQuery, Store};

fn read<T>(env: &mut Env, f: impl FnOnce(&dyn Reader, &Ctx) -> loom::error::Result<T>) -> T {
    let now = env.now();
    let cfg = env.cfg.clone();
    env.db.read(|r| f(r, &human().resolve(r, &cfg, now, Source::Cli)?)).unwrap()
}

fn spawn(sid: &str, kind: RunKind, work: Option<&str>) -> Spawn {
    Spawn {
        session_id: Some(sid.into()),
        kind,
        work_id: work.map(str::to_string),
        headline: Some("Build it".into()),
        agent_type: Some("general-purpose".into()),
        queued_run: None,
        at: None,
        reserved: false,
    }
}

fn admit(env: &mut Env, sid: &str, tool: &str, s: &Spawn) -> Admit {
    env.as_(&session(sid), |tx, ctx| ops::queue::admit(tx, ctx, tool, s))
}

fn place(a: Admit) -> ops::queue::Place {
    match a {
        Admit::Queued(p) => p,
        Admit::Go => panic!("expected a queued start"),
    }
}

/// Three finished builder runs of an hour each: the typical builder run is an hour.
fn hour_long_history(env: &mut Env) {
    for n in 0..3 {
        let w = env.work(&format!("done {n}"));
        let r = env.builder("s0", &w).unwrap();
        env.advance(60);
        env.as_(&session("s0"), |tx, ctx| ops::run::stop(tx, ctx, &r.id, RunOutcome::Completed, None));
    }
}

#[test]
fn the_builder_limit_queues_with_place_and_eta_and_only_builders_count() {
    let mut env = Env::new("coord-queue");
    for s in ["s0", "s1", "s2"] {
        env.start_session(s);
    }
    hour_long_history(&mut env);
    let live: Vec<String> = (0..3).map(|n| env.work(&format!("live {n}"))).collect();
    let full = |env: &mut Env| read(env, |r, ctx| ops::coord::view(r, ctx, Vec::new())).builders_full;
    for (n, w) in live.iter().enumerate() {
        assert!(!full(&mut env), "{n} of 3 builders leaves room");
        env.builder("s0", w).unwrap();
    }
    assert!(full(&mut env), "3 of 3 is full, as the queue below says");
    env.advance(20);
    let w1 = env.work("queued one");
    let w2 = env.work("queued two");

    let p = place(admit(&mut env, "s1", "t1", &spawn("s1", RunKind::Builder, Some(&w1))));
    assert_eq!((p.position, p.of, p.live, p.limit), (1, 1, 3, 3));
    assert_eq!(p.typical_secs, Some(3600));
    assert_eq!(p.eta_secs, Some(40 * 60), "the oldest live builder has 40 minutes left");
    env.advance(1);
    let again = place(admit(&mut env, "s1", "t1b", &spawn("s1", RunKind::Builder, Some(&w1))));
    assert_eq!((again.run_id.clone(), again.position), (p.run_id.clone(), 1), "asking again keeps its place");
    let p2 = place(admit(&mut env, "s2", "t2", &spawn("s2", RunKind::Builder, Some(&w2))));
    assert_eq!((p2.position, p2.of), (2, 2));
    assert_eq!(p2.eta_secs, Some(39 * 60), "three live builders free three slots at once");

    for k in [RunKind::Reviewer, RunKind::Research, RunKind::Qa] {
        assert!(matches!(admit(&mut env, "s2", &format!("r-{k}"), &spawn("s2", k, Some(&w2))), Admit::Go), "{k}");
    }

    for k in [RunKind::Reviewer, RunKind::Research, RunKind::Qa] {
        let input = RunStart { kind: k, enforce: false, ..start(&w2) };
        let r = env.as_(&session("s2"), |tx, ctx| ops::run::start(tx, ctx, &input)).unwrap();
        env.as_(&session("s2"), |tx, ctx| ops::run::stop(tx, ctx, &r.id, RunOutcome::Completed, None));
    }
    let inbox = env.as_(&session("s1"), |tx, ctx| ops::inbox::list(tx, ctx, "s1"));
    assert!(!inbox.iter().any(|i| i.kind == ty::CAPACITY_FREED), "a non-builder run ending frees no builder slot");

    let first = read(&mut env, |r, _| {
        r.runs(&loom::store::RunQuery {
            kind: Some(RunKind::Builder),
            states: ops::live_states(),
            ..Default::default()
        })
    })[0]
        .clone();
    env.as_(&session("s0"), |tx, ctx| ops::run::stop(tx, ctx, &first.id, RunOutcome::Completed, None));
    let inbox = env.as_(&session("s1"), |tx, ctx| ops::inbox::list(tx, ctx, "s1"));
    let freed = inbox.iter().find(|i| i.kind == ty::CAPACITY_FREED).expect("the head of the queue hears it");
    assert!(freed.text.contains(&w1) && freed.text.contains("Spawn that builder again"), "{}", freed.text);

    assert!(
        matches!(admit(&mut env, "s2", "t2c", &spawn("s2", RunKind::Builder, Some(&w2))), Admit::Queued(_)),
        "not its turn"
    );
    assert!(matches!(admit(&mut env, "s1", "t1c", &spawn("s1", RunKind::Builder, Some(&w1))), Admit::Go));
    let held = env.as_(&session("s1"), |tx, ctx| ops::queue::take(tx, ctx.now, "s1", Some("general-purpose")));
    let held = held.expect("the start let through holds its slot until SubagentStart");
    assert_eq!(held.queued_run.as_deref(), Some(p.run_id.as_str()));
    let mut input = start(&w1);
    input.agent_id = Some("ag-1".into());
    input.enforce = false;
    input.promote = held.queued_run.clone();
    let run = env.as_(&session("s1"), |tx, ctx| ops::run::start(tx, ctx, &input)).unwrap();
    assert_eq!(run.id, p.run_id, "the queued run is the one that starts");
    assert_eq!(run.exec_state, ExecState::Running);
}

#[test]
fn a_start_let_through_holds_its_slot_and_a_dead_session_leaves_the_queue() {
    let mut env = Env::new("coord-pending");
    for s in ["s0", "s1", "s2"] {
        env.start_session(s);
    }
    let a = env.work("a");
    let b = env.work("b");
    env.builder("s0", &a).unwrap();
    env.builder("s0", &b).unwrap();
    let c = env.work("c");
    assert!(matches!(admit(&mut env, "s1", "t1", &spawn("s1", RunKind::Builder, Some(&c))), Admit::Go));
    let p = place(admit(&mut env, "s2", "t2", &spawn("s2", RunKind::Builder, None)));
    assert_eq!((p.live, p.eta_secs), (3, None), "the pending start counts; no history, no ETA");

    env.as_(&session("s2"), |tx, ctx| ops::session::end(tx, ctx, "s2", "other", None));
    env.as_(&human(), |tx, ctx| ops::run::sweep(tx, ctx));
    assert_eq!(env.run(&p.run_id).exec_state, ExecState::Killed, "an ended session's start leaves the queue");
    env.advance(3);
    env.as_(&human(), |tx, ctx| ops::run::sweep(tx, ctx));
    let left = read(&mut env, |r, _| r.meta_prefix("spawn."));
    assert!(left.is_empty(), "a pending start nobody recorded stops holding a slot: {left:?}");
}

#[test]
fn a_second_session_on_the_same_audit_is_warned_and_topics_retire() {
    let mut env = Env::new("coord-topic");
    env.start_session("s1");
    env.start_session("s2");
    let w = env.work_with(loom::domain::input::WorkCreate { title: "Email security".into(), ..Default::default() });
    let first =
        env.as_(&session("s1"), |tx, ctx| ops::topic::claim(tx, ctx, &format!("{w} audit"), None, None, &|_, _| None));
    assert!(first.clashes.is_empty());
    assert_eq!(first.hold.work_id.as_deref(), Some(w.as_str()), "a topic naming an item is on it");
    let second = env.as_(&session("s2"), |tx, ctx| {
        ops::topic::claim(tx, ctx, &format!("Audit {w} DKIM in prod data"), None, None, &|_, _| None)
    });
    assert_eq!(second.clashes.len(), 1);
    assert_eq!(second.clashes[0].why, format!("both {w} audit"));
    let warning = ops::topic::warning(&second.hold.value, &second.clashes).unwrap();
    assert!(warning.contains("is on \"") && warning.contains("loom room ask"), "{warning}");
    let fix =
        env.as_(&session("s2"), |tx, ctx| ops::topic::claim(tx, ctx, &format!("{w} fix"), None, None, &|_, _| None));
    assert!(fix.clashes.is_empty(), "the same item, other work");
    let again =
        env.as_(&session("s1"), |tx, ctx| ops::topic::claim(tx, ctx, &format!("{w} audit"), None, None, &|_, _| None));
    assert_eq!(again.hold.id, first.hold.id, "claiming it again is the same claim");

    env.as_(&session("s1"), |tx, ctx| ops::session::end(tx, ctx, "s1", "other", None));
    let live = read(&mut env, |r, ctx| {
        ops::hold::live(r, ctx.now, &HoldQuery { kinds: vec![HoldKind::Topic], ..Default::default() })
    });
    assert!(live.iter().all(|h| h.session_id.as_deref() == Some("s2")), "an ended session's topics retire");
    env.as_(&human(), |tx, ctx| ops::run::sweep(tx, ctx));
    let released = read(&mut env, |r, _| r.hold(&first.hold.id)).unwrap();
    assert_eq!(released.released_why.as_deref(), Some("its session ended or went silent"));
    let err = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::hold::release(tx, ctx, &second.hold.id, None));
    assert!(err.is_err(), "only its session or the owner drops a live hold");
}

fn pr(n: i64, branch: &str, base: &str, files: &[&str]) -> Pr {
    Pr {
        also_work: vec![],
        url: format!("https://github.com/acme/acme-app/pull/{n}"),
        repo: "acme/acme-app".into(),
        number: n,
        author_id: Some("owner".into()),
        branch: Some(branch.into()),
        base: Some(base.into()),
        work_id: None,
        title: Some(format!("PR {n}")),
        state: PrState::Open,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Pending,
        checks: json!([]),
        head_sha: Some(format!("{n:040}")),
        merge_sha: None,
        opened_at: None,
        merged_at: None,
        synced_at: T0.parse().unwrap(),
        detail: PrDetail {
            files: files.iter().map(|f| f.to_string()).collect(),
            changed_files: Some(files.len() as u32),
            ..Default::default()
        },
    }
}

fn taken(n: u64, path: &str, source: &str) -> ops::reserve::Taken {
    ops::reserve::Taken { number: n, path: path.into(), source: source.into() }
}

#[test]
fn migration_numbers_are_handed_out_once_and_released_by_the_merge() {
    let mut env = Env::new("coord-reserve");
    env.start_session("s1");
    env.start_session("s2");
    let mig = "src/main/resources/db/migration";
    env.as_(&human(), |tx, _| tx.upsert_pr(&pr(504, "item-9-x", "release", &[&format!("{mig}/V141__a.sql")])));
    let repo = "acme-app";
    let git = vec![taken(140, &format!("{mig}/V140__b.sql"), "origin/release")];
    let r1 = env.as_(&session("s1"), |tx, ctx| {
        ops::reserve::migration(tx, ctx, repo, Some("item-10-y"), git.clone(), vec!["origin/release".into()], false)
    });
    assert_eq!((r1.number, r1.file_prefix.as_str()), (142, "V142"));
    assert_eq!(r1.above.as_ref().map(|t| t.source.as_str()), Some("app#504"));
    let r2 = env.as_(&session("s2"), |tx, ctx| {
        ops::reserve::migration(tx, ctx, repo, Some("item-11-z"), git.clone(), vec![], false)
    });
    assert_eq!(r2.number, 143, "above the other session's reservation");
    let again = env.as_(&session("s1"), |tx, ctx| {
        ops::reserve::migration(tx, ctx, repo, Some("item-10-y"), git.clone(), vec![], false)
    });
    assert!(again.again && again.number == 142, "the branch's own number again");

    let mut merged = pr(510, "item-10-y", "release", &[&format!("{mig}/V142__c.sql")]);
    merged.state = PrState::Merged;
    env.as_(&human(), |tx, _| tx.upsert_pr(&merged));
    let gh = loom::cli::app::Caller { actor_id: Some("service:gh".into()), ..Default::default() };
    env.as_(&human(), |tx, _| {
        tx.upsert_actor(&Actor {
            id: "service:gh".into(),
            kind: ActorKind::Service,
            name: None,
            gh_login: None,
            linear_id: None,
            is_self: false,
        })
    });
    env.emit(&gh, Source::Sync, |ctx| ctx.event(ty::PR_MERGED).subject(merged.url.clone()));
    let h = read(&mut env, |r, _| r.hold(&r1.hold.id)).unwrap();
    assert_eq!(h.released_why.as_deref(), Some(format!("{} merged", merged.url).as_str()));

    let goose = vec![taken(179, "migrations/000179_ds.up.sql", "origin/main")];
    let r3 =
        env.as_(&session("s2"), |tx, ctx| ops::reserve::migration(tx, ctx, "acme-domains", None, goose, vec![], false));
    assert_eq!(r3.file_prefix, "000180", "the repo's own form");
}

#[test]
fn ports_are_reserved_once() {
    let mut env = Env::new("coord-port");
    env.start_session("s1");
    env.start_session("s2");
    let busy = |p: u16| p != 7300;
    let a = env.as_(&session("s1"), |tx, ctx| ops::reserve::port(tx, ctx, Some("app dev"), "h", &busy));
    let b = env.as_(&session("s2"), |tx, ctx| ops::reserve::port(tx, ctx, None, "h", &busy));
    assert_eq!((a.value.as_str(), b.value.as_str()), ("7301", "7302"), "a listening port and a held one are skipped");
}

/// A clone of acme-app under the test's `[gh] clones`: commits on branches, for what `git merge-tree` says.
struct GitClone {
    dir: PathBuf,
}

impl GitClone {
    fn new(env: &Env) -> GitClone {
        let dir = env.dir.join("clones").join("acme-app");
        std::fs::create_dir_all(&dir).unwrap();
        let c = GitClone { dir };
        c.git(&["init", "-q", "-b", "release"]);
        c.commit("web/src/lib/result-tabs.tsx", "one\ntwo\nthree\nfour\nfive\n", "base");
        c
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.dir)
            .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn commit(&self, file: &str, body: &str, msg: &str) -> String {
        let path = self.dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
        self.git(&["add", file]);
        self.git(&["commit", "-q", "-m", msg]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// A branch off release with one commit writing `body` to `file`; its head.
    fn branch(&self, name: &str, file: &str, body: &str) -> String {
        self.git(&["checkout", "-q", "-b", name, "release"]);
        let head = self.commit(file, body, name);
        self.git(&["checkout", "-q", "release"]);
        head
    }
}

/// 26 Nov: overlap notices fired on files git merged cleanly. Sessions hear about a pair once, and only when
/// `git merge-tree` of the two heads conflicts or both add one migration number; the board still shows the rest.
#[test]
fn overlapping_branches_warn_both_sessions_once() {
    let mut env = Env::new("coord-overlap");
    env.start_session("s1");
    env.start_session("s2");
    env.as_(&session("s1"), |tx, ctx| ops::claim::name_session(tx, ctx, Some("s1"), "Kaze"));
    env.as_(&session("s2"), |tx, ctx| ops::claim::name_session(tx, ctx, Some("s2"), "Hikari"));
    let c = GitClone::new(&env);
    let tabs = "web/src/lib/result-tabs.tsx";
    let mut a = pr(168, "item-168-tabs", "release", &[tabs, "pnpm-lock.yaml", "web/a.ts"]);
    a.head_sha = Some(c.branch("item-168-tabs", tabs, "ONE\ntwo\nthree\nfour\nfive\n"));
    let mut b = pr(159, "item-159-tabs", "release", &[tabs, "pnpm-lock.yaml"]);
    b.head_sha = Some(c.branch("item-159-tabs", tabs, "uno\ntwo\nthree\nfour\nfive\n"));
    let stacked = pr(170, "item-170-on-168", "item-168-tabs", &[tabs]);
    // Same file, other lines: git merges it cleanly.
    let mut clean = pr(171, "item-171-tabs-end", "release", &[tabs]);
    clean.head_sha = Some(c.branch("item-171-tabs-end", tabs, "one\ntwo\nthree\nfour\nFIVE\n"));
    clean.author_id = Some("teammate".into());
    env.as_(&human(), |tx, _| {
        for p in [&a, &b, &stacked, &clean] {
            tx.upsert_pr(p)?;
        }
        Ok(())
    });
    env.as_(&session("s1"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Pr, &a.url, ClaimHow::Auto, None));
    env.as_(&session("s2"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Pr, &b.url, ClaimHow::Auto, None));

    let found = read(&mut env, ops::overlap::find);
    let pairs: Vec<(String, String, ops::overlap::Conflict)> =
        found.iter().map(|o| (o.a.branch.clone(), o.b.branch.clone(), o.conflict)).collect();
    assert!(
        !pairs.iter().any(|(x, y, _)| [x.as_str(), y.as_str()].contains(&"item-170-on-168")
            && [x.as_str(), y.as_str()].contains(&"item-168-tabs")),
        "a stack is no overlap: {pairs:?}"
    );
    assert!(found.iter().all(|o| o.files == vec![tabs.to_string()]), "the lockfile is ignored");
    let between = |x: &str, y: &str| {
        found
            .iter()
            .find(|o| (o.a.branch == x && o.b.branch == y) || (o.a.branch == y && o.b.branch == x))
            .map(|o| o.conflict)
    };
    assert_eq!(between("item-168-tabs", "item-159-tabs"), Some(ops::overlap::Conflict::Merge), "{pairs:?}");
    assert_eq!(between("item-168-tabs", "item-171-tabs-end"), Some(ops::overlap::Conflict::Clean), "{pairs:?}");

    let fresh = env.as_(&human(), |tx, ctx| ops::overlap::warn(tx, ctx));
    assert_eq!(fresh.len(), 1, "only the real conflict is told: {fresh:?}");
    for (sid, other) in [("s1", "Hikari's item-159-tabs"), ("s2", "Kaze's item-168-tabs")] {
        let inbox = env.as_(&session(sid), |tx, ctx| ops::inbox::list(tx, ctx, sid));
        let msg = inbox.iter().find(|i| i.text.contains(other)).unwrap_or_else(|| panic!("{sid}: {inbox:?}"));
        assert!(msg.text.contains("overlap in acme-app") && msg.text.contains(tabs), "{}", msg.text);
        assert!(!inbox.iter().any(|i| i.text.contains("item-171-tabs-end")), "a clean merge is no notice");
        assert!(msg.text.contains("loom coord ack acme-app"), "the notice says how to settle it: {}", msg.text);
    }
    assert!(env.as_(&human(), |tx, ctx| ops::overlap::warn(tx, ctx)).is_empty(), "once per pair");
    // A file more in common is no second notice for the same pair.
    let mut b2 = b.clone();
    b2.detail.files.push("web/a.ts".into());
    b2.detail.changed_files = Some(3);
    env.as_(&human(), |tx, _| tx.upsert_pr(&b2));
    assert!(env.as_(&human(), |tx, ctx| ops::overlap::warn(tx, ctx)).is_empty(), "once per pair");
    env.as_(&human(), |tx, _| tx.upsert_pr(&b));

    // A worktree's own diff counts before it has a PR; with no head git can read, it shows but is never told.
    let local = |branch: &str, files: &[&str], head: Option<String>| ops::overlap::LocalBranch {
        repo: "acme-app".into(),
        branch: branch.into(),
        base: Some("release".into()),
        files: files.iter().map(|f| f.to_string()).collect(),
        session_id: Some("s2".into()),
        head,
        at: T0.parse().unwrap(),
    };
    // The branch is in the clone (a branch the clone lacks is gone), but its record names no head.
    c.branch("item-172-local", "web/a.ts", "local\n");
    c.branch("item-173-mig", "db/migrations/000042_add_tabs.up.sql", "select 1;\n");
    env.as_(&human(), |tx, _| ops::overlap::record_local(tx, &local("item-172-local", &["web/a.ts"], None)));
    let found = read(&mut env, ops::overlap::find);
    let o = found.iter().find(|o| o.b.branch == "item-172-local" || o.a.branch == "item-172-local").expect("shown");
    assert_eq!(o.conflict, ops::overlap::Conflict::Unchecked);
    assert_eq!(o.b.work_id.as_deref().or(o.a.work_id.as_deref()), Some("ITEM-172"));
    assert!(env.as_(&human(), |tx, ctx| ops::overlap::warn(tx, ctx)).is_empty(), "unchecked is the board's only");

    // Two branches adding migration 42 under different names clash, whatever git says about the files.
    let mig = |n: &str| format!("db/migrations/000042_{n}.up.sql");
    env.as_(&human(), |tx, _| {
        ops::overlap::record_local(tx, &local("item-173-mig", &[mig("add_tabs").as_str()], None))?;
        tx.upsert_pr(&pr(174, "item-174-mig", "release", &[mig("add_cols").as_str()]))
    });
    env.as_(&session("s1"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Pr, &url_of(174), ClaimHow::Auto, None));
    // A pair acknowledged before its notice is shown as settled and never told.
    let exists = read(&mut env, ops::overlap::find).iter().any(|o| {
        [o.a.branch.as_str(), o.b.branch.as_str()].contains(&"item-174-mig")
            && [o.a.branch.as_str(), o.b.branch.as_str()].contains(&"item-168-tabs")
    });
    let acked = env.try_as(&human(), Source::Cli, |tx, ctx| {
        ops::overlap::ack(tx, ctx, "acme-app", "item-174-mig", "item-168-tabs", "174 lands first")
    });
    assert_eq!(acked.is_ok(), exists, "only an overlap that exists is settled: {acked:?}");
    let found = read(&mut env, ops::overlap::find);
    let pair = |x: &str, y: &str| found.iter().find(|o| (o.a.branch == x && o.b.branch == y) || (o.a.branch == y && o.b.branch == x)).cloned();
    if let Some(o) = pair("item-174-mig", "item-168-tabs") {
        assert!(o.acked, "{o:?}");
    }
    assert!(
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::overlap::ack(tx, ctx, "acme-app", "a", "b", " "))
            .is_err(),
        "a reason is needed"
    );
    let fresh = env.as_(&human(), |tx, ctx| ops::overlap::warn(tx, ctx));
    assert_eq!(fresh.len(), 1, "{fresh:?}");
    assert_eq!((fresh[0].conflict, fresh[0].migrations.clone()), (ops::overlap::Conflict::Migration, vec![42]));
    // Acknowledging the migration clash settles it: shown as acknowledged, no notice again.
    let (x, y) = (fresh[0].a.branch.clone(), fresh[0].b.branch.clone());
    // Only the owner or one of the two sessions settles it, and only an overlap that exists.
    env.start_session("s9");
    let outsider =
        env.try_as(&session("s9"), Source::Cli, |tx, ctx| ops::overlap::ack(tx, ctx, "acme-app", &x, &y, "not mine"));
    assert_eq!(outsider.map_err(|e| e.exit), Err(3), "a session outside the pair can't settle it");
    let none = env.try_as(&human(), Source::Cli, |tx, ctx| {
        ops::overlap::ack(tx, ctx, "acme-app", "item-1-none", "item-2-none", "no such overlap")
    });
    assert!(none.is_err(), "no overlap between those branches");
    let party = fresh[0].a.session_id.clone().expect("a session holds the branch");
    env.as_(&session(&party), |tx, ctx| ops::overlap::ack(tx, ctx, "acme-app", &y, &x, "173 takes 43"));
    let again = read(&mut env, ops::overlap::find);
    assert!(again.iter().find(|o| o.a.branch == x && o.b.branch == y).is_some_and(|o| o.acked), "either order");
    let inbox = env.as_(&session("s1"), |tx, ctx| ops::inbox::list(tx, ctx, "s1"));
    assert!(inbox.iter().any(|i| i.text.contains("both add migration 42")), "{inbox:?}");
}

/// Two PRs landing on different branches never overlap, however their heads conflict, so there is nothing to
/// settle; the same pair landing on one branch does.
#[test]
fn branches_landing_on_different_bases_never_overlap() {
    let mut env = Env::new("coord-overlap-bases");
    env.start_session("s1");
    env.start_session("s2");
    let c = GitClone::new(&env);
    let tabs = "web/src/lib/result-tabs.tsx";
    let mut a = pr(180, "item-180-tabs", "release", &[tabs]);
    a.head_sha = Some(c.branch("item-180-tabs", tabs, "ONE\ntwo\nthree\nfour\nfive\n"));
    let mut b = pr(181, "item-181-tabs", "patch-release", &[tabs]);
    b.head_sha = Some(c.branch("item-181-tabs", tabs, "uno\ntwo\nthree\nfour\nfive\n"));
    env.as_(&human(), |tx, _| {
        tx.upsert_pr(&a)?;
        tx.upsert_pr(&b)
    });
    env.as_(&session("s1"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Pr, &a.url, ClaimHow::Auto, None));
    env.as_(&session("s2"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Pr, &b.url, ClaimHow::Auto, None));
    assert!(read(&mut env, ops::overlap::find).is_empty(), "different bases");
    assert!(env.as_(&human(), |tx, ctx| ops::overlap::warn(tx, ctx)).is_empty(), "no notice");
    let ack = env.try_as(&human(), Source::Cli, |tx, ctx| {
        ops::overlap::ack(tx, ctx, "acme-app", "item-180-tabs", "item-181-tabs", "different bases")
    });
    assert!(ack.is_err(), "nothing to settle: {ack:?}");
    // Stacked on b, it lands where b lands.
    let mut top = pr(182, "item-182-tabs", "item-181-tabs", &[tabs]);
    top.head_sha = Some(c.branch("item-182-tabs", tabs, "eins\ntwo\nthree\nfour\nfive\n"));
    env.as_(&human(), |tx, _| tx.upsert_pr(&top));
    assert!(read(&mut env, ops::overlap::find).is_empty(), "the stack lands on patch-release");
    let into_release = Pr { base: Some("release".into()), ..b.clone() };
    env.as_(&human(), |tx, _| tx.upsert_pr(&into_release));
    let found = read(&mut env, ops::overlap::find);
    let pairs: Vec<(&str, &str)> = found.iter().map(|o| (o.a.branch.as_str(), o.b.branch.as_str())).collect();
    assert_eq!(pairs.len(), 2, "with a, as b and as b's stack: {pairs:?}");
    assert!(found.iter().all(|o| o.conflict == ops::overlap::Conflict::Merge), "{pairs:?}");
}

fn url_of(n: i64) -> String {
    format!("https://github.com/acme/acme-app/pull/{n}")
}

#[test]
fn a_merged_branch_takes_no_part_in_overlaps() {
    let mut env = Env::new("coord-overlap-merged");
    env.start_session("s1");
    let file = "internal/email/security.go";
    let open = pr(862, "ana-dmarc", "release", &[file]);
    // Raijin's branch merged at 1e0ab576; its worktree record from before the merge is still there.
    let mut merged = pr(853, "item-208-email-security-truth", "release", &[file]);
    merged.state = PrState::Merged;
    merged.head_sha = Some("h853".into());
    let at: loom::clock::Ts = T0.parse().unwrap();
    merged.merged_at = Some(at.plus(std::time::Duration::from_secs(600)));
    env.as_(&human(), |tx, _| {
        tx.upsert_pr(&open)?;
        tx.upsert_pr(&merged)
    });
    let local = |head: &str, at: loom::clock::Ts| ops::overlap::LocalBranch {
        repo: "acme-app".into(),
        branch: "item-208-email-security-truth".into(),
        base: Some("release".into()),
        files: vec![file.into()],
        session_id: Some("s1".into()),
        head: Some(head.into()),
        at,
    };
    env.as_(&human(), |tx, _| ops::overlap::record_local(tx, &local("h852", at)));
    assert!(read(&mut env, ops::overlap::find).is_empty(), "recorded before the merge");
    env.advance(30);
    env.as_(&human(), |tx, ctx| ops::overlap::record_local(tx, &local("h853", ctx.now)));
    assert!(read(&mut env, ops::overlap::find).is_empty(), "the head that merged");
    assert!(env.as_(&human(), |tx, ctx| ops::overlap::warn(tx, ctx)).is_empty());

    env.as_(&human(), |tx, _| {
        tx.upsert_actor(&Actor {
            id: "service:gh".into(),
            kind: ActorKind::Service,
            name: None,
            gh_login: None,
            linear_id: None,
            is_self: false,
        })
    });
    let gh = loom::cli::app::Caller { actor_id: Some("service:gh".into()), ..Default::default() };
    env.emit(&gh, Source::Sync, |ctx| ctx.event(ty::PR_MERGED).subject(merged.url.clone()));
    assert!(read(&mut env, |r, _| r.meta_prefix("files.")).is_empty(), "the merge retires the record");

    // New commits on the branch after the merge are new work.
    env.advance(5);
    env.as_(&human(), |tx, ctx| ops::overlap::record_local(tx, &local("h900", ctx.now)));
    assert_eq!(read(&mut env, ops::overlap::find).len(), 1);
}

#[test]
fn processes_show_their_owner_and_a_stop_hint_once_idle_or_gone() {
    let mut env = Env::new("coord-proc");
    env.start_session("s1");
    env.as_(&session("s1"), |tx, ctx| ops::claim::name_session(tx, ctx, Some("s1"), "Kaze"));
    let clones = env.dir.join("clones");
    let dev = clones.join("acme-app/web").display().to_string();
    env.as_(&human(), |tx, ctx| {
        let mut s = tx.session("s1")?.unwrap();
        s.cwd = Some(clones.join("acme-app").display().to_string());
        tx.upsert_session(&s)?;
        ops::room::set_presence(tx, "s1", "idle", ctx.now)
    });
    let reg = env.as_(&session("s1"), |tx, ctx| ops::reserve::process(tx, ctx, 4242, "app dev server", None, "h"));
    let listeners = vec![
        loom::host::Proc {
            pid: 5173,
            command: "node".into(),
            ports: vec![5173],
            cwd: Some(dev.clone()),
            rss_bytes: Some(1),
        },
        loom::host::Proc {
            pid: 9,
            command: "ControlCe".into(),
            ports: vec![7000],
            cwd: Some("/".into()),
            rss_bytes: None,
        },
    ];
    let orb =
        vec![loom::host::Proc { pid: 77, command: "OrbStack".into(), rss_bytes: Some(2 << 30), ..Default::default() }];
    let alive = |p: u32| p != 999;
    let view = |env: &mut Env| {
        read(env, |r, ctx| {
            ops::process::view(
                r,
                ctx,
                &ops::process::Seen { listeners: &listeners, orbstack: &orb, host: "h", alive: &alive },
            )
        })
    };
    let v = view(&mut env);
    let names: Vec<&str> = v.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, vec!["app dev server", "node", "OrbStack"], "a listener outside the clones is not ours");
    assert_eq!(v[1].holder.as_deref(), Some("Kaze"), "found by its directory");
    assert!(v.iter().take(2).all(|p| p.stop_hint.is_none()), "a session idle for a moment");
    assert!(v[2].stop_hint.as_deref().unwrap().contains("orb stop"));
    env.advance(150);
    let v = view(&mut env);
    assert!(v[0].stop_hint.as_deref().unwrap().starts_with("Kaze has been idle 2h"), "{:?}", v[0].stop_hint);
    assert!(v[0].stop_hint.as_deref().unwrap().contains(&format!("loom claim drop {}", reg.id)));
    let again = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::reserve::process(tx, ctx, 4242, "x", None, "h"));
    assert_eq!(again.unwrap().id, reg.id);
}

struct Bin {
    dir: PathBuf,
}

impl Drop for Bin {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Bin {
    fn new(name: &str, builders: u32) -> Bin {
        let dir = temp_dir(name);
        let cfg = TEST_CONFIG
            .replace("ancestors = [\"claude\"]", "ancestors = [\"loom-test-claude\"]")
            .replace("builders = 4", &format!("builders = {builders}"))
            .replace("clones = \"~/Work/acme\"", &format!("clones = \"{}\"", toml_path(&dir.join("clones"))))
            .replace("\"~/Work/acme/.worktrees/.loom-target\"", &format!("\"{}\"", toml_path(&dir.join("builds"))))
            .replace("\"~/Work/acme/.worktrees\"", &format!("\"{}\"", toml_path(&dir.join("worktrees"))));
        std::fs::write(dir.join("loom.toml"), cfg).unwrap();
        // Hooks never create the database; the session that runs them has one.
        drop(loom::store::Db::open(&dir.join("data/loom.db")).unwrap());
        Bin { dir }
    }

    fn cmd(&self, args: &[&str], env: &[(&str, &str)]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_loom"));
        c.args(args)
            .env("LOOM_DB", self.dir.join("data/loom.db"))
            .env("LOOM_CONFIG", self.dir.join("loom.toml"))
            .env("LOOM_NOW", T0)
            .env_remove("LOOM_SESSION")
            .env_remove("LOOM_AGENT")
            .env_remove("LOOM_RUN")
            .env_remove("LOOM_ACTOR")
            .env_remove("LOOM_HOST_FACTS")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CLAUDECODE")
            .env_remove("CODEX_THREAD_ID")
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("CARGO_INCREMENTAL")
            .env_remove("LOOM_TARGET_HELD");
        for (k, v) in env {
            c.env(k, v);
        }
        stand_in::apply(&mut c, &self.dir);
        c
    }

    fn json(&self, args: &[&str], env: &[(&str, &str)]) -> (i32, Value, String) {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let out = self.cmd(&all, env).output().unwrap();
        let v = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        (out.status.code().unwrap_or(-1), v, String::from_utf8_lossy(&out.stderr).into_owned())
    }

    fn hook(&self, name: &str, input: Value) -> Value {
        self.hook_with(name, input, &[])
    }

    fn hook_with(&self, name: &str, input: Value, env: &[(&str, &str)]) -> Value {
        let mut child = self.cmd(&["hook", name], env).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        use std::io::Write;
        child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap() }
    }

    fn agent(&self, tool: &str, prompt: &str, ty: &str) -> Value {
        self.hook(
            "pre-agent",
            json!({"session_id": "s1", "cwd": "/w", "hook_event_name": "PreToolUse", "tool_name": "Agent",
                   "tool_use_id": tool, "tool_input": {"prompt": prompt, "subagent_type": ty, "description": "x"}}),
        )
    }

    fn subagent(&self, agent: &str, ty: &str) {
        self.hook(
            "subagent-start",
            json!({"session_id": "s1", "agent_id": agent, "agent_type": ty, "hook_event_name": "SubagentStart"}),
        );
    }

    fn facts(&self, free: f64) -> String {
        self.facts_disk(free, 50)
    }

    /// A git checkout under the test's folder, with a CI workflow or without one.
    fn repo(&self, name: &str, ci: bool) -> PathBuf {
        let dir = self.dir.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(Command::new("git").args(["init", "-q"]).current_dir(&dir).status().unwrap().success());
        if ci {
            std::fs::create_dir_all(dir.join(".github/workflows")).unwrap();
            std::fs::write(dir.join(".github/workflows/ci.yml"), "on: push\n").unwrap();
        }
        std::fs::canonicalize(dir).unwrap()
    }

    /// Records one finished heavy run, so later runs have a measured cost and may run beside each other.
    fn measured(&self) {
        let ok = self.facts(60.0);
        let out = self
            .cmd(&["lock", "run", "heavy", "--local", "--fresh", "--", "true"], &[("LOOM_HOST_FACTS", &ok)])
            .current_dir(&self.dir)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    }

    fn facts_disk(&self, free: f64, disk_gb: u64) -> String {
        let p = self.dir.join(format!("facts-{free}-{disk_gb}.json"));
        let f = json!({"free_memory_pct": free, "swap_used_bytes": 1u64 << 30, "disk_free_bytes": disk_gb << 30, "load_1m": 2.0});
        std::fs::write(&p, f.to_string()).unwrap();
        p.display().to_string()
    }
}

/// The hooks keep a resumed subagent's process current: SubagentStart for a run loom already has, and a tool call of
/// one whose recorded process is gone.
#[cfg(unix)]
#[test]
fn the_hooks_track_a_resumed_subagent_under_its_new_process() {
    let b = Bin::new("coord-resumed-process", 3);
    // The runtime the hooks run under is this test (where no agent runs it); the pids the hooks name live under it.
    let now = std::process::id();
    let runtime = now.to_string();
    let env = [("CLAUDE_PID", runtime.as_str())];
    b.hook_with(
        "session-start",
        json!({"session_id": "s1", "cwd": "/w", "source": "startup", "hook_event_name": "SessionStart"}),
        &env,
    );
    let mut exiting = Command::new("sleep").arg("60").spawn().unwrap();
    let old = exiting.id();
    let start = |agent: &str, pid: u32| {
        b.hook_with(
            "subagent-start",
            json!({"session_id": "s1", "agent_id": agent, "agent_pid": pid, "agent_type": "general-purpose",
                   "hook_event_name": "SubagentStart"}),
            &env,
        )
    };
    let state = |agent: &str| {
        let runs = b.json(&["run", "list"], &[]).1;
        let run = runs.as_array().unwrap().iter().find(|r| r["agent_id"] == agent).cloned();
        run.unwrap()["exec_state"].as_str().unwrap().to_string()
    };
    let tracked = |agent: &str| {
        let mut db = loom::store::Db::open(&b.dir.join("data/loom.db")).unwrap();
        db.read(|r| r.meta(&format!("run.agent_pid.{}", r.run_by_agent(agent)?.unwrap().id))).unwrap()
    };
    start("ag-1", old);
    start("ag-2", old);
    assert_eq!(tracked("ag-1"), Some(old.to_string()), "a process under the runtime");
    exiting.kill().unwrap();
    exiting.wait().unwrap();
    assert_eq!((state("ag-1"), state("ag-2")), ("lost".into(), "lost".into()));
    start("ag-1", now);
    assert_eq!(tracked("ag-1"), Some(now.to_string()), "SubagentStart of a run loom already has");
    assert_eq!(state("ag-1"), "running", "and it is back before any tool call");
    for agent in ["ag-1", "ag-2"] {
        b.hook_with(
            "post-tool",
            json!({"session_id": "s1", "cwd": "/w", "agent_id": agent, "agent_pid": now, "hook_event_name": "PostToolUse",
                   "tool_name": "Read", "tool_use_id": format!("t-{agent}"), "tool_input": {}, "tool_response": {}}),
            &env,
        );
        assert_eq!(tracked(agent), Some(now.to_string()), "{agent}");
        assert_eq!(state(agent), "running", "{agent}");
    }
    // A pid outside the runtime's tree, named by the hook's input, is never recorded.
    start("ag-3", 1);
    assert_ne!(tracked("ag-3"), Some("1".to_string()), "init is no agent's process");
}

/// `loom session name` from a subagent renames only that subagent's handle; it cannot
/// rename its session with `--session`, an agent with no run is refused, and the session itself still renames.
#[test]
fn session_name_routes_to_the_calling_subagent_or_its_session() {
    let b = Bin::new("session-name-routing", 2);
    b.hook(
        "session-start",
        json!({"session_id": "s1", "cwd": "/w", "source": "startup", "hook_event_name": "SessionStart"}),
    );
    b.subagent("ag-1", "general-purpose");
    assert_eq!(b.json(&["session", "name", "Parent"], &[("LOOM_SESSION", "s1")]).0, 0);
    let agent = [("LOOM_SESSION", "s1"), ("LOOM_AGENT", "ag-1")];
    let (code, out, err) = b.json(&["session", "name", "History"], &agent);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out["handle"], "Parent/History", "{out}");
    let (code, _, err) = b.json(&["session", "name", "Other", "--session", "s1"], &agent);
    assert_ne!(code, 0, "a subagent cannot rename its session: {err}");
    let (code, _, err) = b.json(&["session", "name", "Ghost"], &[("LOOM_SESSION", "s1"), ("LOOM_AGENT", "ag-none")]);
    assert_ne!(code, 0, "an agent with no run renames nothing: {err}");
    let who = b.json(&["room", "who"], &[("LOOM_SESSION", "s1")]).1;
    let handles: Vec<&str> = who["members"].as_array().unwrap().iter().filter_map(|m| m["handle"].as_str()).collect();
    assert!(handles.contains(&"Parent") && handles.contains(&"Parent/History"), "{who}");
    assert!(!handles.iter().any(|h| h.starts_with("Other") || h.starts_with("Ghost")), "{who}");
}

#[test]
fn review_scope_allows_only_review_writes_on_the_named_target_and_session() {
    let b = Bin::new("review-scope", 2);
    for sid in ["s1", "s2"] {
        b.hook(
            "session-start",
            json!({"session_id": sid, "cwd": "/w", "source": "startup", "hook_event_name": "SessionStart"}),
        );
    }
    assert_eq!(b.json(&["session", "name", "Reviewer"], &[("LOOM_SESSION", "s1")]).0, 0);
    let mut db = loom::store::Db::open(&b.dir.join("data/loom.db")).unwrap();
    db.write(|tx| {
        for (repo, n) in [("acme/acme-app", 7), ("acme/acme-app", 8), ("acme/acme-web", 7)] {
            let mut row = pr(n, "checks", "main", &[]);
            row.repo = repo.into();
            row.url = format!("https://github.com/{repo}/pull/{n}");
            row.author_id = Some("teammate".into());
            tx.upsert_pr(&row)?;
        }
        Ok(())
    })
    .unwrap();
    let denied = |id: &str, sid: &str, command: &str| {
        let out = b.hook(
            "pre-bash",
            json!({"session_id": sid, "cwd": "/w", "hook_event_name": "PreToolUse",
            "tool_name": "Bash", "tool_use_id": id, "tool_input": {"command": command}}),
        );
        out["hookSpecificOutput"]["permissionDecision"] == "deny"
    };
    let approve = "gh pr review --approve https://github.com/acme/acme-app/pull/7";
    assert!(denied("unscoped", "s1", approve));

    let (code, decision, err) = b.json(
        &[
            "decide",
            "ask",
            "PR review",
            "Allow a review?",
            "Unblocks review",
            "--kind",
            "approval",
            "--situation",
            "A teammate opened a pull request and needs a reviewer",
        ],
        &[],
    );
    assert_eq!(code, 0, "{err} {decision}");
    let id = decision["id"].as_str().unwrap();
    let (code, _, err) = b.json(&["decide", "answer", id, "Approve"], &[]);
    assert_eq!(code, 0, "{err}");
    let grant = |target: &str| {
        let (code, _, err) = b.json(&["decide", "scope", id, "--who", "Reviewer", "--pr-review", target], &[]);
        assert_eq!(code, 0, "{err}");
    };
    grant("acme/acme-app#7");
    assert!(!denied("approved", "s1", approve));
    assert!(!denied("comment", "s1", "gh pr comment 7 -R github.com/acme/acme-app -b 'Looks good'"));
    assert_eq!(b.json(&["session", "name", "Reviewer"], &[("LOOM_SESSION", "s2")]).0, 0);
    assert!(denied("other-session", "s2", approve));
    for (id, command) in [
        ("other-pr", "gh pr review 8 --approve -R github.com/acme/acme-app"),
        ("other-repo", "gh pr review https://github.com/acme/acme-web/pull/7 --approve"),
        ("merge", "gh pr merge 7 --squash -R acme/acme-app"),
        ("update-branch", "gh pr update-branch 7 -R acme/acme-app"),
        ("edit", "gh pr edit 7 -R acme/acme-app --title changed"),
        ("delete-comment", "gh pr comment 7 -R github.com/acme/acme-app --delete-last --yes"),
        ("edit-comment", "gh pr comment 7 -R github.com/acme/acme-app --edit-last -b changed"),
    ] {
        assert!(denied(id, "s1", command), "{command}");
    }
    assert_eq!(b.json(&["session", "name", "Other"], &[("LOOM_SESSION", "s2")]).0, 0);
    grant("acme/acme-app");
    assert!(!denied("repo-wide", "s1", "gh pr review 8 --approve -R github.com/acme/acme-app"));
    grant("acme/acme-app#8");
    assert!(denied("superseded-scope", "s1", approve));
}

/// A `Kind: reviewer` run needs the owner's grant like any other, its own item's PR included, and the refusal names
/// the grant to ask for.
#[test]
fn a_reviewer_run_without_a_grant_is_refused() {
    let b = Bin::new("coord-reviewer-run", 3);
    b.hook(
        "session-start",
        json!({"session_id": "s1", "cwd": "/w", "source": "startup", "hook_event_name": "SessionStart"}),
    );
    let (code, w, err) = b.json(&["work", "new", "Reminders", "--repo", "acme-app", "--type", "feature"], &[]);
    assert_eq!(code, 0, "{err}");
    let w = w["work"]["id"].as_str().unwrap().to_string();
    let mut db = loom::store::Db::open(&b.dir.join("data/loom.db")).unwrap();
    let mut theirs = pr(41, "item-9-x", "release", &[]);
    theirs.work_id = Some(w.clone());
    theirs.author_id = Some("ana".into());
    let url = theirs.url.clone();
    db.write(|tx| tx.upsert_pr(&theirs)).unwrap();
    b.agent("t1", &format!("Work: {w}\nKind: reviewer\nReview the PR."), "general-purpose");
    b.subagent("ag-1", "general-purpose");
    let runs = b.json(&["run", "list"], &[]).1;
    let run = runs.as_array().unwrap().iter().find(|r| r["agent_id"] == "ag-1").unwrap().clone();
    assert_eq!((run["kind"].as_str(), run["work_id"].as_str()), (Some("reviewer"), Some(w.as_str())), "{run}");
    let out = b.hook(
        "pre-bash",
        json!({"session_id": "s1", "agent_id": "ag-1", "cwd": "/w",
        "hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_use_id": "t2",
        "tool_input": {"command": format!("gh pr review --approve {url}")}}),
    );
    let out = &out["hookSpecificOutput"];
    assert_eq!(out["permissionDecision"], "deny", "{out}");
    let why = out["permissionDecisionReason"].as_str().unwrap();
    assert!(why.contains("--pr-review") && why.contains("#41"), "{why}");
}

#[test]
fn hooks_enforce_the_builder_limit_where_agents_start_and_record_kinds() {
    let b = Bin::new("coord-hooks", 1);
    b.hook(
        "session-start",
        json!({"session_id": "s1", "cwd": "/w", "source": "startup", "hook_event_name": "SessionStart"}),
    );
    let (_, w, _) = b.json(
        &["work", "new", "Coordination", "--repo", "acme-engineering", "--type", "feature", "--horizon", "now"],
        &[],
    );
    let id = w["work"]["id"].as_str().unwrap().to_string();

    let go = b.agent("t1", &format!("Work: {id}\nBuild the queue"), "general-purpose");
    assert!(go.is_null(), "a builder within the limit starts: {go}");
    b.subagent("a1", "general-purpose");
    let (_, runs, _) = b.json(&["run", "list", "--live"], &[]);
    let a1 = runs.as_array().unwrap().iter().find(|r| r["agent_id"] == "a1").unwrap().clone();
    assert_eq!((a1["kind"].as_str(), a1["work_id"].as_str()), (Some("builder"), Some(id.as_str())));

    let refused = b.agent("t2", &format!("Work: {id}\nFix the board strip"), "general-purpose");
    let out = &refused["hookSpecificOutput"];
    assert_eq!(out["permissionDecision"], "deny", "{refused}");
    let why = out["permissionDecisionReason"].as_str().unwrap();
    assert!(why.contains("builders 1/1") && why.contains("place 1 of 1") && why.contains("Kind: reviewer"), "{why}");

    let review = b.agent("t3", &format!("Work: {id}\nReview the queue PR at its head"), "general-purpose");
    assert!(review.is_null(), "a reviewer doesn't count: {review}");
    b.subagent("a3", "general-purpose");
    let research = b.agent("t4", "Find where the gate opens", "Explore");
    assert!(research.is_null());
    b.subagent("a4", "Explore");
    let (_, runs, _) = b.json(&["run", "list", "--live"], &[]);
    let kind = |a: &str| {
        runs.as_array().unwrap().iter().find(|r| r["agent_id"] == a).unwrap()["kind"].as_str().unwrap().to_string()
    };
    assert_eq!((kind("a3"), kind("a4")), ("reviewer".to_string(), "research".to_string()));

    let (_, coord, _) = b.json(&["coord"], &[]);
    assert_eq!(coord["queue"].as_array().unwrap().len(), 1, "{coord}");
    let topics: BTreeSet<String> =
        coord["topics"].as_array().unwrap().iter().map(|t| t["value"].as_str().unwrap().to_string()).collect();
    assert!(topics.contains(&format!("{id}: Review the queue PR at its head")), "{topics:?}");

    b.hook(
        "session-start",
        json!({"session_id": "s2", "cwd": "/w", "source": "startup", "hook_event_name": "SessionStart"}),
    );
    let dup = b.hook(
        "pre-agent",
        json!({"session_id": "s2", "cwd": "/w", "hook_event_name": "PreToolUse", "tool_name": "Agent", "tool_use_id": "t9",
               "tool_input": {"prompt": format!("Work: {id}\nRe-review the queue PR"), "subagent_type": "general-purpose"}}),
    );
    let ctx = dup["hookSpecificOutput"]["additionalContext"].as_str().unwrap_or_default();
    assert!(ctx.contains("looks like work already running"), "a second session on the same review is warned: {dup}");
}

#[test]
fn a_heavy_run_waits_for_the_machine_and_health_says_why() {
    let b = Bin::new("coord-guard", 3);
    let low = b.facts(10.0);
    let out = b
        .cmd(&["lock", "run", "heavy", "--local", "--wait", "1s", "--", "true"], &[("LOOM_HOST_FACTS", &low)])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "{err}");
    assert!(err.contains("free memory 10% (needs 15%)"), "{err}");
    let (_, locks, _) = b.json(&["lock", "list"], &[]);
    assert_eq!(locks, json!([]), "the lease goes back when it gives up");

    let ok = b.facts(60.0);
    let out = b.cmd(&["lock", "run", "heavy", "--local", "--", "true"], &[("LOOM_HOST_FACTS", &ok)]).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));

    let (code, h, _) = b.json(&["health"], &[("LOOM_HOST_FACTS", &low)]);
    assert_eq!(code, 3);
    assert_eq!(h["verdict"]["ok"], false);
    assert_eq!(h["verdict"]["why"], "free memory 10% (needs 15%)");
    let (code, _, _) = b.json(&["health"], &[("LOOM_HOST_FACTS", &ok)]);
    assert_eq!(code, 0);
}

/// The heavy lock admits `holders = 2` runs; each one still starts only while the machine has room.
#[cfg(unix)] // Unix commands and process signals in the fixture
#[test]
fn two_heavy_runs_hold_at_once_and_the_guard_checks_each() {
    // Outside a repo: the runs share no target folder, so only the slots and the guard decide.
    let b = Bin::new("coord-holders", 3);
    b.measured();
    let (ok, low_disk) = (b.facts(60.0), b.facts_disk(60.0, 5));
    let held = |b: &Bin| b.json(&["lock", "list"], &[]).1.as_array().map_or(0, |a| a.len());
    let until_held = |b: &Bin, n: usize| {
        let t = std::time::Instant::now();
        while held(b) < n {
            assert!(t.elapsed().as_secs() < 15, "{n} leases never held");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };
    // Holders run until the test releases them (30 s at most), so a slow machine can't end a lease early.
    let release = b.dir.join("release");
    let hold = format!("i=0; until [ -f '{}' ] || [ $i -ge 600 ]; do sleep 0.05; i=$((i+1)); done", release.display());
    let first = b
        .cmd(&["lock", "run", "heavy", "--local", "--wait", "6s", "--", "sh", "-c", &hold], &[("LOOM_HOST_FACTS", &ok)])
        .current_dir(&b.dir)
        .start();
    until_held(&b, 1);
    let out = b
        .cmd(&["lock", "run", "heavy", "--local", "--wait", "1s", "--", "true"], &[("LOOM_HOST_FACTS", &low_disk)])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "{err}");
    assert!(err.contains("free disk 5 GB (needs 10 GB)"), "{err}");
    assert_eq!(held(&b), 1, "the second lease goes back when the guard holds it");

    let second = b
        .cmd(&["lock", "run", "heavy", "--local", "--wait", "6s", "--", "sh", "-c", &hold], &[("LOOM_HOST_FACTS", &ok)])
        .current_dir(&b.dir)
        .start();
    until_held(&b, 2);
    let out = b
        .cmd(&["lock", "run", "heavy", "--local", "--wait", "1s", "--", "true"], &[("LOOM_HOST_FACTS", &ok)])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "a third waits: {err}");
    assert!(err.contains("waiting for heavy"), "{err}");
    let out = b.cmd(&["health"], &[("LOOM_HOST_FACTS", &ok)]).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("heavy 2/2"));
    let (_, cap, _) = b.json(&["capacity"], &[]);
    assert!(cap["line"].as_str().unwrap().contains("heavy 2/2"), "{cap}");
    std::fs::write(&release, "").unwrap();
    for mut c in [first, second] {
        assert!(c.wait().unwrap().success());
    }
    assert_eq!(held(&b), 0);
}

#[test]
fn reserve_migration_reads_the_clone_and_claim_topic_warns_through_the_binary() {
    let b = Bin::new("coord-bin", 3);
    let clone = b.dir.join("clones/acme-domains");
    std::fs::create_dir_all(clone.join("migrations")).unwrap();
    std::fs::write(clone.join("migrations/000179_ds.up.sql"), "select 1;").unwrap();
    let git = |args: &[&str]| {
        let s = Command::new("git").arg("-C").arg(&clone).args(args).output().unwrap();
        assert!(s.status.success(), "{args:?}: {}", String::from_utf8_lossy(&s.stderr));
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["-c", "user.email=t@t", "-c", "user.name=t", "add", "."]);
    git(&["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-qm", "first"]);
    git(&["update-ref", "refs/remotes/origin/release", "HEAD"]);
    let s1 = [("LOOM_SESSION", "s1")];
    b.hook(
        "session-start",
        json!({"session_id": "s1", "cwd": "/w", "source": "startup", "hook_event_name": "SessionStart"}),
    );
    let (code, r, err) = b.json(&["reserve", "migration", "domains", "--branch", "item-12-ds"], &s1);
    assert_eq!(code, 0, "{err}");
    assert_eq!((r["number"].as_u64(), r["file_prefix"].as_str()), (Some(180), Some("000180")));
    assert_eq!(r["above"]["source"], "origin/release");
    let (_, list, _) = b.json(&["reserve", "list"], &[]);
    assert_eq!(list[0]["branch"], "item-12-ds");

    b.hook(
        "session-start",
        json!({"session_id": "s2", "cwd": "/w", "source": "startup", "hook_event_name": "SessionStart"}),
    );
    let (code, _, _) = b.json(&["claim", "topic", "trademark scan fix"], &s1);
    assert_eq!(code, 0);
    let (_, c, err) = b.json(&["claim", "topic", "fix the trademark scan"], &[("LOOM_SESSION", "s2")]);
    assert_eq!(c["clashes"][0]["why"], "same words", "{c}");
    assert!(err.contains("looks like work already running"), "{err}");
    let id = c["hold"]["id"].as_str().unwrap();
    let (code, _, _) = b.json(&["claim", "drop", id], &s1);
    assert_eq!(code, 3, "another live session's topic");
    let (code, d, _) = b.json(&["claim", "drop", id], &[("LOOM_SESSION", "s2")]);
    assert_eq!((code, d["released_why"].as_str()), (0, Some("released")));
}

/// A slot notice sent while a start waited is dropped once that start runs, and a queued start
/// whose session already runs a builder on its item is not told a slot is free.
#[test]
fn a_start_that_runs_or_was_superseded_hears_no_slot_notice() {
    let mut env = Env::new("coord-stale-notice");
    for s in ["s0", "s1"] {
        env.start_session(s);
    }
    let live: Vec<Run> = (0..3)
        .map(|n| {
            let w = env.work(&format!("live {n}"));
            env.builder("s0", &w).unwrap()
        })
        .collect();
    let w1 = env.work("queued");
    let p = place(admit(&mut env, "s1", "t1", &spawn("s1", RunKind::Builder, Some(&w1))));
    env.as_(&session("s0"), |tx, ctx| ops::run::stop(tx, ctx, &live[0].id, RunOutcome::Completed, None));
    assert!(matches!(admit(&mut env, "s1", "t1b", &spawn("s1", RunKind::Builder, Some(&w1))), Admit::Go));
    let held = env.as_(&session("s1"), |tx, ctx| ops::queue::take(tx, ctx.now, "s1", Some("general-purpose")));
    let mut input = start(&w1);
    input.agent_id = Some("ag-1".into());
    input.enforce = false;
    input.promote = held.unwrap().queued_run;
    let run = env.as_(&session("s1"), |tx, ctx| ops::run::start(tx, ctx, &input)).unwrap();
    assert_eq!(run.id, p.run_id);
    let inbox = env.as_(&session("s1"), |tx, ctx| ops::inbox::list(tx, ctx, "s1"));
    assert!(!inbox.iter().any(|i| i.kind == ty::CAPACITY_FREED), "its start already runs: {inbox:?}");

    let w2 = env.work("again");
    let q = place(admit(&mut env, "s1", "t2", &spawn("s1", RunKind::Builder, Some(&w2))));
    let mut other = run.clone();
    other.id = "01RUNNINGONW2".into();
    other.agent_id = Some("ag-2".into());
    other.work_id = Some(w2.clone());
    env.as_(&human(), |tx, _| tx.insert_run(&other));
    env.as_(&session("s0"), |tx, ctx| ops::run::stop(tx, ctx, &live[1].id, RunOutcome::Completed, None));
    let inbox = env.as_(&session("s1"), |tx, ctx| ops::inbox::list(tx, ctx, "s1"));
    assert!(!inbox.iter().any(|i| i.kind == ty::CAPACITY_FREED), "a builder already runs on {w2}: {inbox:?}");
    assert_eq!(env.run(&q.run_id).exec_state, ExecState::Queued);
}

/// A session waiting for its slot notice asks nothing meanwhile, so its queued start must not time out;
/// when a start does leave the queue, its session hears why.
#[test]
fn a_queued_start_waits_while_its_session_lives_and_its_session_hears_when_it_leaves() {
    let mut env = Env::new("coord-queue-live");
    for s in ["s0", "s1"] {
        env.start_session(s);
    }
    for n in 0..3 {
        let w = env.work(&format!("live {n}"));
        env.builder("s0", &w).unwrap();
    }
    let waits = env.work("waits");
    let p = place(admit(&mut env, "s1", "t1", &spawn("s1", RunKind::Builder, Some(&waits))));
    let dropped = env.work("dropped");
    let q = place(admit(&mut env, "s1", "t2", &spawn("s1", RunKind::Builder, Some(&dropped))));
    env.advance(3 * 60);
    env.as_(&human(), |tx, ctx| ops::queue::expire(tx, ctx));
    assert_eq!(env.run(&p.run_id).exec_state, ExecState::Queued, "past queue_ttl, its session is still live");
    assert_eq!(read(&mut env, ops::queue::view).len(), 2);

    env.as_(&human(), |tx, ctx| ops::work::cancel(tx, ctx, &dropped, "not needed"));
    env.as_(&human(), |tx, ctx| ops::queue::expire(tx, ctx));
    assert_eq!(env.run(&q.run_id).exec_state, ExecState::Killed, "its item is cancelled");
    assert_eq!(env.run(&p.run_id).exec_state, ExecState::Queued);

    env.as_(&session("s1"), |tx, ctx| ops::session::end(tx, ctx, "s1", "other", None));
    env.as_(&human(), |tx, ctx| ops::queue::expire(tx, ctx));
    assert_eq!(env.run(&p.run_id).exec_state, ExecState::Killed, "its session ended");
    let inbox = env.as_(&human(), |tx, ctx| ops::inbox::list(tx, ctx, "s1"));
    let notes: Vec<&str> = inbox.iter().filter(|i| i.kind == ty::RUN_ENDED).map(|i| i.text.as_str()).collect();
    assert_eq!(notes.len(), 2, "{inbox:?}");
    assert!(notes[0].contains(&format!("{dropped} (Build it) left the queue: {dropped} is cancelled")), "{}", notes[0]);
    assert!(notes[1].contains("left the queue: its session ended or went silent"), "{}", notes[1]);
}

/// A freed slot is held for the start at the head of the queue, so another session's spawn can't take it
/// first; unused for 10 minutes it passes to the next start, whose session is told, and the start that let it pass
/// leaves the queue.
#[test]
fn a_freed_slot_waits_for_the_head_of_the_queue_then_passes_on() {
    let mut env = Env::new("coord-reserved-slot");
    for s in ["s0", "s1", "s2", "s3"] {
        env.start_session(s);
    }
    let live: Vec<Run> = (0..3)
        .map(|n| {
            let w = env.work(&format!("live {n}"));
            env.builder("s0", &w).unwrap()
        })
        .collect();
    let (w1, w2) = (env.work("head"), env.work("second"));
    let p1 = place(admit(&mut env, "s1", "t1", &spawn("s1", RunKind::Builder, Some(&w1))));
    env.advance(1);
    let p2 = place(admit(&mut env, "s2", "t2", &spawn("s2", RunKind::Builder, Some(&w2))));
    env.as_(&session("s0"), |tx, ctx| ops::run::stop(tx, ctx, &live[0].id, RunOutcome::Completed, None));
    let freed = |env: &mut Env, sid: &str| {
        let inbox = env.as_(&session(sid), |tx, ctx| ops::inbox::list(tx, ctx, sid));
        inbox.into_iter().filter(|i| i.kind == ty::CAPACITY_FREED).count()
    };
    assert_eq!(freed(&mut env, "s1"), 1);

    let w3 = env.work("newcomer");
    env.advance(1);
    let p3 = place(admit(&mut env, "s3", "t3", &spawn("s3", RunKind::Builder, Some(&w3))));
    assert_eq!(p3.live, 3, "the slot is held for the head");
    assert!(matches!(admit(&mut env, "s2", "t2b", &spawn("s2", RunKind::Builder, Some(&w2))), Admit::Queued(_)));
    assert!(matches!(admit(&mut env, "s1", "t1b", &spawn("s1", RunKind::Builder, Some(&w1))), Admit::Go));
    let held = env.as_(&session("s1"), |tx, ctx| ops::queue::take(tx, ctx.now, "s1", Some("general-purpose")));
    let mut input = start(&w1);
    input.agent_id = Some("ag-1".into());
    input.enforce = false;
    input.promote = held.unwrap().queued_run;
    let run = env.as_(&session("s1"), |tx, ctx| ops::run::start(tx, ctx, &input)).unwrap();
    assert_eq!(run.id, p1.run_id);

    // The next slot is held for s2, which doesn't spawn: after 10 minutes it passes to s3.
    env.as_(&session("s0"), |tx, ctx| ops::run::stop(tx, ctx, &live[1].id, RunOutcome::Completed, None));
    assert_eq!(freed(&mut env, "s2"), 1);
    assert_eq!(freed(&mut env, "s3"), 0);
    env.advance(11);
    env.as_(&human(), |tx, ctx| ops::queue::expire(tx, ctx));
    assert_eq!(freed(&mut env, "s3"), 1, "the slot passed on");
    assert_eq!(freed(&mut env, "s2"), 0, "its notice is stale now");
    assert!(matches!(admit(&mut env, "s2", "t2c", &spawn("s2", RunKind::Builder, Some(&w2))), Admit::Queued(_)));
    assert!(matches!(admit(&mut env, "s3", "t3b", &spawn("s3", RunKind::Builder, Some(&w3))), Admit::Go));
    // A start told its turn that didn't take it leaves the queue instead of being offered every
    // freed slot first; its session hears so and can queue again.
    assert_eq!(env.run(&p2.run_id).exec_state, ExecState::Killed, "abandoned");
    let inbox = env.as_(&session("s2"), |tx, ctx| ops::inbox::list(tx, ctx, "s2"));
    assert!(
        inbox.iter().any(|i| i.kind == ty::RUN_ENDED && i.text.contains("its slot was held 10 min and not taken")),
        "{inbox:?}"
    );
}

/// Most of 24 overlaps were against teammates' PRs idle since September.
#[test]
fn a_pr_idle_past_the_stale_days_is_no_overlap() {
    let mut env = Env::new("coord-overlap-idle");
    let file = "web/src/lib/result-tabs.tsx";
    let mut idle = pr(90, "old-tabs", "release", &[file]);
    idle.detail.updated_at = Some(env.now().minus(std::time::Duration::from_secs(15 * 86_400)));
    let mut fresh = pr(91, "new-tabs", "release", &[file]);
    fresh.detail.updated_at = Some(env.now());
    env.as_(&human(), |tx, _| {
        tx.upsert_pr(&idle)?;
        tx.upsert_pr(&fresh)
    });
    assert!(read(&mut env, ops::overlap::find).is_empty());
    let mut woke = idle.clone();
    woke.detail.updated_at = Some(env.now());
    env.as_(&human(), |tx, _| tx.upsert_pr(&woke));
    assert_eq!(read(&mut env, ops::overlap::find).len(), 1, "it counts again once it moves");
}

/// Owner 2026-11-07: limits are runtime settings over loom.toml's defaults, in force at the next admit; a pool's
/// sessions count against its own limit, and an exempt session never queues.
#[test]
fn capacity_settings_override_the_defaults_and_pools_admit_by_their_own_limit() {
    use ops::capacity::{Change, PoolConfig};
    let mut env = Env::new("coord-pools");
    for (s, name) in [("s0", None), ("yk", Some("Yuki")), ("nt", Some("Natsu"))] {
        env.start_session(s);
        if let Some(n) = name {
            env.as_(&session(s), |tx, ctx| ops::claim::name_session(tx, ctx, None, n));
        }
    }
    for n in 0..3 {
        let w = env.work(&format!("shared {n}"));
        env.builder("s0", &w).unwrap();
    }
    let full = env.work("shared waits");
    assert!(matches!(admit(&mut env, "s0", "t0", &spawn("s0", RunKind::Builder, Some(&full))), Admit::Queued(_)));
    let err = env
        .try_as(&session("s0"), Source::Cli, |tx, ctx| ops::capacity::set(tx, ctx, Change::Builders(4), None))
        .unwrap_err();
    assert_eq!(err.exit, 3, "an agent doesn't raise the limits");
    env.as_(&human(), |tx, ctx| ops::capacity::set(tx, ctx, Change::Builders(4), Some("more room")));
    assert!(
        matches!(admit(&mut env, "s0", "t0", &spawn("s0", RunKind::Builder, Some(&full))), Admit::Go),
        "no restart"
    );
    let set = read(&mut env, |r, _| {
        r.events(&loom::store::EventQuery { kinds: vec![ty::CAPACITY_SET.into()], ..Default::default() })
    });
    assert_eq!(set[0].data["why"], "more room");
    env.as_(&human(), |tx, ctx| ops::capacity::set(tx, ctx, Change::Builders(3), None));

    let pool = PoolConfig { sessions: vec!["Yuki".into(), "Natsu".into()], builders: 1, exempt: vec!["Natsu".into()] };
    env.as_(&human(), |tx, ctx| ops::capacity::set(tx, ctx, Change::Pool("second-account".into(), pool), None));
    let take = |env: &mut Env, sid: &str| {
        env.as_(&session(sid), |tx, ctx| ops::queue::take(tx, ctx.now, sid, Some("general-purpose")));
    };
    let y1 = env.work("yuki one");
    assert!(matches!(admit(&mut env, "yk", "t1", &spawn("yk", RunKind::Builder, Some(&y1))), Admit::Go), "own pool");
    take(&mut env, "yk");
    env.subagent("yk", "ag-y1", &y1);
    let y2 = env.work("yuki two");
    let p = place(admit(&mut env, "yk", "t2", &spawn("yk", RunKind::Builder, Some(&y2))));
    assert_eq!((p.live, p.limit), (1, 1), "queued at its pool's limit");

    for n in 0..3 {
        let w = env.work(&format!("audit {n}"));
        assert!(matches!(admit(&mut env, "nt", &format!("a{n}"), &spawn("nt", RunKind::Builder, Some(&w))), Admit::Go));
        take(&mut env, "nt");
        env.subagent("nt", &format!("ag-n{n}"), &w);
    }
    let cap = read(&mut env, ops::capacity::compute);
    let load = |name: &str| cap.limits.iter().find(|l| l.name == name).map(|l| (l.load, l.limit));
    assert_eq!(load("builders"), Some((3, Some(3))), "the exempt and pooled builders aren't the shared pool's");
    assert_eq!(load("pool:second-account"), Some((1, Some(1))));
    assert!(cap.line.contains("second-account 1/1"), "{}", cap.line);

    env.as_(&human(), |tx, ctx| ops::capacity::set(tx, ctx, Change::Holders("heavy".into(), 3), None));
    assert_eq!(read(&mut env, |r, ctx| ops::lock::holders(r, ctx.cfg, "heavy")), 3);

    env.as_(&human(), |tx, ctx| ops::capacity::set(tx, ctx, Change::Builders(5), None));
    assert_eq!(read(&mut env, |r, ctx| ops::capacity::builders_limit(r, ctx.cfg)), Some(5));
    env.as_(&human(), |tx, ctx| ops::capacity::set(tx, ctx, Change::ClearBuilders, Some("follow the machine")));
    let (limit, default) =
        read(&mut env, |r, ctx| Ok((ops::capacity::builders_limit(r, ctx.cfg)?, ctx.cfg.capacity.builders)));
    assert_eq!((limit, default), (Some(3), Some(3)), "the ceiling set here is gone; loom.toml's is what is left");
}

/// A builder in a long Bash call (a test run, a background command it waits on) sends no
/// heartbeat but is alive: it is never marked lost while the call is in flight.
#[test]
fn a_run_with_a_call_in_flight_is_not_lost() {
    let mut env = Env::new("coord-call-alive");
    env.start_session("s1");
    let w = env.work("long tests");
    let run = env.subagent("s1", "ag-1", &w);
    let call = ops::call::Call {
        tool_use_id: "toolu_long".into(),
        session: "s1".into(),
        agent: Some("ag-1".into()),
        command: "cargo test".into(),
        calls_loom: false,
        blocks: None,
        at: env.now(),
    };
    env.as_(&human(), |tx, _| ops::call::start(tx, &call));
    env.advance(40);
    env.as_(&human(), |tx, ctx| ops::run::sweep(tx, ctx));
    assert_eq!(env.run(&run.id).exec_state, ExecState::Running, "its call is still running");
    env.as_(&human(), |tx, _| ops::call::finish(tx, "toolu_long"));
    env.as_(&human(), |tx, ctx| ops::run::sweep(tx, ctx));
    assert_eq!(env.run(&run.id).exec_state, ExecState::Lost);
}

/// A PR idle a week is no overlap (`[coord] overlap_idle`).
#[test]
fn a_pr_idle_a_week_is_no_overlap() {
    let mut env = Env::new("coord-overlap-week");
    let file = "web/src/lib/result-tabs.tsx";
    let mut idle = pr(92, "old-tabs", "release", &[file]);
    idle.detail.updated_at = Some(env.now().minus(std::time::Duration::from_secs(8 * 86_400)));
    let fresh = pr(93, "new-tabs", "release", &[file]);
    env.as_(&human(), |tx, _| {
        tx.upsert_pr(&idle)?;
        tx.upsert_pr(&fresh)
    });
    assert!(read(&mut env, ops::overlap::find).is_empty());
}

/// A combined branch that merged another branch in doesn't overlap with it.
#[test]
fn a_branch_that_contains_the_other_is_no_overlap() {
    let mut env = Env::new("coord-overlap-contains");
    let dir = env.dir.join("clones").join("acme-app");
    std::fs::create_dir_all(&dir).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(&["init", "-q", "-b", "release"]);
    git(&["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "base"]);
    git(&["checkout", "-q", "-b", "item-1-part"]);
    std::fs::write(dir.join("tabs.tsx"), "a\n").unwrap();
    git(&["add", "tabs.tsx"]);
    git(&["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-q", "-m", "part"]);
    let part = git(&["rev-parse", "HEAD"]);
    git(&["checkout", "-q", "-b", "item-2-combined"]);
    git(&["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "more"]);
    let combined = git(&["rev-parse", "HEAD"]);
    let mut a = pr(94, "item-1-part", "release", &["tabs.tsx"]);
    a.head_sha = Some(part);
    let mut b = pr(95, "item-2-combined", "release", &["tabs.tsx"]);
    b.head_sha = Some(combined);
    b.author_id = Some("teammate".into());
    env.as_(&human(), |tx, _| {
        tx.upsert_pr(&a)?;
        tx.upsert_pr(&b)
    });
    assert!(read(&mut env, ops::overlap::find).is_empty(), "the combined branch carries the part");
    b.head_sha = Some("9".repeat(40));
    env.as_(&human(), |tx, _| tx.upsert_pr(&b));
    assert_eq!(read(&mut env, ops::overlap::find).len(), 1, "without containment it is an overlap");
}

fn write_facts(path: &std::path::Path, free: f64, swap_gb: f64, disk_gb: u64) {
    let f = json!({"free_memory_pct": free, "swap_used_bytes": (swap_gb * (1u64 << 30) as f64) as u64,
                   "disk_free_bytes": disk_gb << 30, "load_1m": 2.0, "cpus": 8});
    std::fs::write(path, f.to_string()).unwrap();
}

fn until(what: &str, secs: u64, mut done: impl FnMut() -> bool) {
    let t = std::time::Instant::now();
    while !done() {
        assert!(t.elapsed().as_secs() < secs, "timed out waiting for {what}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// With a heavy slot free, a second run still waits while measured swap is past the limit (a lone run with
/// that swap and memory free may start), says why, and starts once the machine recovers.
#[test]
fn a_second_heavy_run_waits_on_the_machine_with_a_slot_free_and_starts_when_it_recovers() {
    let b = Bin::new("coord-admit", 3);
    let facts = b.dir.join("facts.json");
    write_facts(&facts, 40.0, 6.5, 50);
    let f = facts.display().to_string();
    let held = |b: &Bin| b.json(&["lock", "list"], &[]).1.as_array().map_or(0, |a| a.len());
    let mut first = b.cmd(&["lock", "run", "heavy", "--local", "--", "sleep", "6"], &[("LOOM_HOST_FACTS", &f)]).start();
    until("the first lease", 5, || held(&b) == 1);
    let out = b.cmd(&["health"], &[("LOOM_HOST_FACTS", &f)]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("the next heavy run waits: swap used 6.5 GB (limit 6 GB)"),
        "health says it in words: {text}"
    );
    let second = b
        .cmd(&["lock", "run", "heavy", "--local", "--wait", "20s", "--", "true"], &[("LOOM_HOST_FACTS", &f)])
        .stderr(Stdio::piped())
        .start();
    std::thread::sleep(std::time::Duration::from_millis(2500));
    write_facts(&facts, 40.0, 2.0, 50);
    let out = second.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    assert!(err.contains("another heavy run is going"), "{err}");
    assert!(err.contains("the machine has room again; starting"), "{err}");
    assert!(first.wait().unwrap().success());
}

/// Dates everything under `dir` years back, so `clean.build_idle` holds for it.
#[cfg(unix)] // find and touch
fn age(dir: &std::path::Path) {
    let _ = Command::new("find").arg(dir).args(["-exec", "touch", "-t", "202001010000", "{}", "+"]).status();
}

/// Low disk cleans what is safe first (an orphaned build folder here) and blocks only if that
/// isn't enough.
#[cfg(unix)] // Unix commands and process signals in the fixture
#[test]
fn low_disk_cleans_first_and_blocks_only_when_that_is_not_enough() {
    let b = Bin::new("coord-disk", 3);
    b.hook(
        "session-start",
        json!({"session_id": "s1", "cwd": "/w", "hook_event_name": "SessionStart", "source": "startup"}),
    );
    for name in ["gone-worktree", "busy-worktree"] {
        let worktree = b.dir.join("worktrees").join(name);
        b.hook(
            "post-tool",
            json!({"session_id": "s1", "cwd": "/w", "hook_event_name": "PostToolUse", "tool_name": "Bash",
                   "tool_use_id": format!("t-{name}"), "tool_response": {"stdout": ""},
                   "tool_input": {"command": format!("git worktree add {} -b {name}", worktree.display())}}),
        );
    }
    let orphan = b.dir.join("builds/gone-worktree");
    std::fs::create_dir_all(orphan.join("debug")).unwrap();
    std::fs::write(orphan.join("debug/big"), vec![0u8; 4096]).unwrap();
    age(&orphan);
    // A main clone's build folder has no worktree behind it to be gone, and a busy one has a file open (in
    // use, never "touched recently", keeps a folder).
    let clone = b.dir.join("builds/acme-app");
    std::fs::create_dir_all(clone.join("debug")).unwrap();
    age(&clone);
    let busy = b.dir.join("builds/busy-worktree");
    std::fs::create_dir_all(busy.join("debug/deps")).unwrap();
    age(&busy);
    std::fs::write(busy.join("debug/deps/new.o"), b"x").unwrap();
    let open = std::fs::File::open(busy.join("debug/deps/new.o")).unwrap();
    let facts = b.dir.join("facts.json");
    write_facts(&facts, 60.0, 1.0, 5);
    let f = facts.display().to_string();
    let out = b
        .cmd(&["lock", "run", "heavy", "--local", "--wait", "1s", "--", "true"], &[("LOOM_HOST_FACTS", &f)])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("the build did not fit; Freed"), "cleaned first: {err}");
    assert!(!orphan.exists(), "the orphaned build folder went");
    assert!(clone.exists() && busy.exists(), "a main clone's build and one in use stay");
    drop(open);
    assert_eq!(out.status.code(), Some(3), "still too little disk: it blocks: {err}");
    assert!(err.contains("free disk 5 GB (needs 10 GB)"), "{err}");

    std::fs::create_dir_all(&orphan).unwrap();
    age(&orphan);
    let run = b
        .cmd(&["lock", "run", "heavy", "--local", "--wait", "20s", "--", "true"], &[("LOOM_HOST_FACTS", &f)])
        .stderr(Stdio::piped())
        .start();
    until("the clean", 10, || !orphan.exists());
    write_facts(&facts, 60.0, 1.0, 40);
    let out = run.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0), "enough after the clean: it runs: {}", String::from_utf8_lossy(&out.stderr));
}

/// The caches `loom clean` lists, by name, with why each is skipped (null when it would go).
fn caches(v: &Value) -> Vec<(String, Value)> {
    let items = v["items"].as_array().unwrap().iter().filter(|i| i["kind"] == "cache");
    items.map(|i| (i["what"].as_str().unwrap().to_string(), i["skipped"].clone())).collect()
}

/// A test's `loom clean --apply` reaches only the stand-in: each prune loom would run resolves to a fake, and each
/// fake ran with the stand-in HOME. A low-disk heavy run prunes no shared cache at all.
#[cfg(all(unix, feature = "test-fault"))]
#[test]
fn a_tests_cleanup_never_reaches_the_real_machine() {
    let b = Bin::new("coord-clean-stand-in", 3);
    let low_disk = b.facts_disk(60.0, 5);
    let out = b
        .cmd(&["lock", "run", "heavy", "--local", "--wait", "1s", "--", "true"], &[("LOOM_HOST_FACTS", &low_disk)])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(stand_in::cleanup_log(&b.dir), "", "shared caches are only `loom clean`'s: {err}");
    let (code, _, err) = b.json(&["clean", "--apply"], &[]);
    assert_eq!(code, 0, "{err}");
    let root = stand_in::root(&b.dir);
    let pruned = stand_in::cleanup_log(&b.dir);
    for (tool, args) in
        [("go", "clean -cache"), ("pnpm", "store prune"), ("docker", "builder prune -f --filter until=72h")]
    {
        let line = format!("{} {args}", root.join("bin").join(tool).display());
        assert!(pruned.lines().any(|l| l == line), "{tool} is the stand-in's: {pruned}\n{err}");
    }
    assert_eq!(pruned.lines().count(), 3, "{pruned}");
    let calls = stand_in::tools_log(&b.dir);
    let home = format!("HOME={}", root.join("home").display());
    assert!(!calls.is_empty() && calls.lines().all(|l| l.ends_with(&home)), "{calls}");
    assert!(!calls.contains("prune") && !calls.contains("clean -cache"), "probes only, prunes are recorded: {calls}");
}

/// Writes a file of `mb` megabytes at `path`.
#[cfg(all(unix, feature = "test-fault"))]
fn write_mb(path: &std::path::Path, mb: usize) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, vec![7u8; mb * 1_000_000]).unwrap();
}

/// `clean` lists each cache with its size, and `clean --apply` frees what it listed: the go build cache and the pnpm
/// store's unused packages are gone, and the total is what each prune measurably freed.
#[cfg(all(unix, feature = "test-fault"))]
#[test]
fn clean_frees_what_it_lists_and_says_how_much() {
    let b = Bin::new("coord-clean-frees", 3);
    let root = stand_in::root(&b.dir);
    let (go_cache, store) = (root.join("home/go-build"), root.join("home/pnpm-store"));
    write_mb(&go_cache.join("a/b"), 3);
    write_mb(&store.join("used"), 1);
    write_mb(&store.join("unused"), 2);
    let prune = |args: &str, dir: &std::path::Path| format!("[ \"$1 $2\" = '{args}' ] && rm -rf '{}'", dir.display());
    stand_in::fake(&root, "go", &prune("clean -cache", &go_cache));
    stand_in::fake(&root, "pnpm", &prune("store prune", &store.join("unused")));
    let item =
        |v: &Value, what: &str| v["items"].as_array().unwrap().iter().find(|i| i["what"] == what).cloned().unwrap();

    let (code, plan, err) = b.json(&["clean"], &[]);
    assert_eq!(code, 0, "{err}");
    let go = item(&plan, "go build cache");
    assert!(go["bytes"].as_u64().unwrap() >= 3_000_000, "listed with its size: {go}");
    assert_eq!(go["path"], go_cache.display().to_string(), "{go}");
    let pnpm = item(&plan, "pnpm store");
    assert!(pnpm["bytes"].as_u64().unwrap() >= 3_000_000 && pnpm["at_most"] == true, "the store, up to: {pnpm}");
    assert!(plan["freed_bytes"].as_u64().unwrap() >= 3_000_000, "{plan}");

    let (code, v, err) = b.json(&["clean", "--apply"], &[("LOOM_TEST_CLEANUP_LOG", "run")]);
    assert_eq!(code, 0, "{err}");
    assert!(!go_cache.exists(), "the go build cache went: {v}");
    assert!(!store.join("unused").exists() && store.join("used").exists(), "only unused packages went: {v}");
    let freed = |what: &str| item(&v, what)["freed_bytes"].as_u64().unwrap_or_default();
    assert!(freed("go build cache") >= 3_000_000, "{v}");
    assert!((2_000_000..3_000_000).contains(&freed("pnpm store")), "the store's unused part: {v}");
    assert!(v["freed_bytes"].as_u64().unwrap() >= 5_000_000, "the sum of what each freed: {v}");
}

/// `clean --apply --only` removes just the items it names: a picked build-units row frees its units and says how
/// much, while the other row's units and an unpicked stale shared folder stay; an id no longer in the plan comes back
/// kept.
#[cfg(all(unix, feature = "test-fault"))]
#[test]
fn clean_apply_only_removes_the_named_rows() {
    let b = Bin::new("coord-clean-only", 3);
    let target = b.dir.join("builds/units-target");
    let mut ledger = String::new();
    let mut binaries = Vec::new();
    for (unit, worktree) in [("loom-1111111111111111", "gone-a"), ("loom-2222222222222222", "gone-b")] {
        let fp = target.join("debug/.fingerprint").join(unit);
        std::fs::create_dir_all(&fp).unwrap();
        std::fs::write(fp.join("test-lib-loom"), "fp").unwrap();
        std::fs::write(fp.join("invoked.timestamp"), "").unwrap();
        write_mb(&target.join("debug/deps").join(unit), 1);
        binaries.push(target.join("debug/deps").join(unit));
        ledger.push_str(&format!("debug\t{unit}\t{}\n", b.dir.join(worktree).display()));
    }
    std::fs::write(target.join(".loom-units"), ledger).unwrap();
    // One of loom's shared folders, unused for three weeks: it would go whole, if picked.
    let shared = b.dir.join("builds/loom-0a1b2c3d-rust");
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join(".loom-target"), "loom-0a1b2c3d-rust").unwrap();
    write_mb(&shared.join("debug/big"), 1);
    // A fixed date in 2001: long past the stale age, and no wall-clock read in tests.
    let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    for dir in [shared.join("debug"), shared.clone()] {
        std::fs::File::open(&dir).unwrap().set_modified(long_ago).unwrap();
    }

    let (code, plan, err) = b.json(&["clean"], &[]);
    assert_eq!(code, 0, "{err}");
    let items = plan["items"].as_array().unwrap().clone();
    let id_of =
        |pick: &dyn Fn(&Value) -> bool| items.iter().find(|i| pick(i)).map(|i| i["id"].as_str().unwrap().to_string());
    let a = id_of(&|i| i["kind"] == "units" && i["what"].as_str().unwrap().contains("gone-a")).expect("gone-a's row");
    assert!(id_of(&|i| i["kind"] == "units" && i["what"].as_str().unwrap().contains("gone-b")).is_some(), "{plan}");
    let folder = id_of(&|i| i["kind"] == "units" && i["what"].as_str().unwrap().contains("loom-0a1b2c3d-rust"));
    assert!(folder.is_some(), "the stale shared folder is listed: {plan}");

    let args = ["clean", "--apply", "--only", &a, "--only", "no-such-item"];
    let (code, v, err) = b.json(&args, &[("LOOM_TEST_CLEANUP_LOG", "run")]);
    assert_eq!(code, 0, "{err}");
    assert!(!binaries[0].exists(), "the picked row's units went: {v}");
    assert!(binaries[1].exists(), "the other row's units stay: {v}");
    assert!(shared.join("debug/big").exists(), "the unpicked shared folder stays: {v}");
    let done = v["items"].as_array().unwrap();
    assert_eq!(done.len(), 2, "only what was named: {v}");
    let row = done.iter().find(|i| i["id"] == a.as_str()).unwrap();
    assert!(row["freed_bytes"].as_u64().unwrap() >= 1_000_000, "the row says what it freed: {row}");
    assert_eq!(v["freed_bytes"], row["freed_bytes"], "the total is the rows': {v}");
    let kept = done.iter().find(|i| i["id"] == "no-such-item").unwrap();
    assert!(kept["kind"] == "kept" && kept["skipped"].as_str().is_some(), "{kept}");
}

/// A heavy run going on the machine keeps the caches even when this loom's own database holds no heavy lease.
#[cfg(all(unix, feature = "test-fault"))]
#[test]
fn caches_wait_for_a_heavy_run_from_another_database() {
    let b = Bin::new("coord-clean-machine-busy", 3);
    stand_in::set_processes(&b.dir, "4000 1 /usr/local/bin/loom lock run heavy -- cargo test\n4001 4000 cargo test\n");
    let low_disk = b.facts_disk(60.0, 5);
    let out = b
        .cmd(&["lock", "run", "heavy", "--local", "--wait", "1s", "--", "true"], &[("LOOM_HOST_FACTS", &low_disk)])
        .output()
        .unwrap();
    assert_eq!(stand_in::cleanup_log(&b.dir), "", "{}", String::from_utf8_lossy(&out.stderr));
    let (code, v, err) = b.json(&["clean"], &[]);
    assert_eq!(code, 0, "{err}");
    let listed = caches(&v);
    let names: Vec<&str> = listed.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["go build cache", "pnpm store", "docker build cache"], "each listed as skipped: {v}");
    assert!(listed.iter().all(|(_, s)| s.as_str().is_some_and(|s| s.contains("heavy run pid 4000"))), "{v}");

    stand_in::set_processes(&b.dir, "");
    let (_, v, _) = b.json(&["clean"], &[]);
    let going: Vec<String> = caches(&v).into_iter().filter(|(_, s)| s.is_null()).map(|(n, _)| n).collect();
    assert_eq!(going, ["go build cache", "pnpm store", "docker build cache"], "a quiet machine: {v}");
}

/// Docker's build cache is left while an image build is going; the other caches still go.
#[cfg(all(unix, feature = "test-fault"))]
#[test]
fn docker_build_cache_waits_for_an_image_build() {
    let b = Bin::new("coord-clean-image-build", 3);
    stand_in::set_processes(&b.dir, "5000 1 docker buildx build -t app .\n");
    let (_, listed, _) = b.json(&["clean"], &[]);
    let docker = caches(&listed).into_iter().find(|(n, _)| n == "docker build cache").unwrap();
    assert!(docker.1.as_str().unwrap().contains("container build pid 5000"), "listed as skipped: {listed}");
    let (code, v, err) = b.json(&["clean", "--apply"], &[]);
    assert_eq!(code, 0, "{err}");
    let listed = caches(&v);
    assert!(listed.iter().any(|(n, s)| n == "go build cache" && s.is_null()), "{v}");
    let docker = listed.iter().find(|(n, _)| n == "docker build cache").unwrap();
    assert!(docker.1.as_str().unwrap().contains("container build pid 5000"), "{v}");
    let pruned = stand_in::cleanup_log(&b.dir);
    assert!(pruned.contains("go clean") && pruned.contains("pnpm store prune"), "{pruned}");
    assert!(!pruned.contains("docker"), "{pruned}");
}

/// A build that starts while the other caches are pruned still stops Docker's prune: it is checked again right
/// before it runs.
#[cfg(all(unix, feature = "test-fault"))]
#[test]
fn docker_prune_checks_again_right_before_it_runs() {
    let b = Bin::new("coord-clean-late-build", 3);
    let root = stand_in::root(&b.dir);
    let build = format!(
        "[ \"$1 $2\" = 'store prune' ] && echo '5000 1 docker build .' > '{}'",
        root.join("processes").display()
    );
    stand_in::fake(&root, "pnpm", &build);
    let (code, v, err) = b.json(&["clean", "--apply"], &[("LOOM_TEST_CLEANUP_LOG", "run")]);
    assert_eq!(code, 0, "{err}");
    let calls = stand_in::tools_log(&b.dir);
    assert!(calls.contains("pnpm store prune"), "the fakes ran: {calls}");
    assert!(!calls.contains("docker builder prune"), "{calls}");
    let docker = caches(&v).into_iter().find(|(n, _)| n == "docker build cache").unwrap();
    assert!(docker.1.as_str().unwrap().contains("container build pid 5000"), "{v}");
}

/// Scripts named like the cleanup tools in `dir/real`; each logs a prune it is asked for to `dir/real-pruned`.
#[cfg(all(unix, feature = "test-fault"))]
fn tools_off_the_stand_in(dir: &std::path::Path) -> (PathBuf, PathBuf) {
    let real = dir.join("real");
    std::fs::create_dir_all(&real).unwrap();
    let pruned = dir.join("real-pruned");
    for tool in stand_in::CLEANUP_TOOLS {
        let script = format!(
            "#!/bin/sh\ncase \"$1 $2\" in\n  'store path') echo /x ;;\n  \
             clean*|store*|builder*) echo \"{tool} $*\" >> '{}' ;;\n  env*) echo /x ;;\n  \
             --version*) echo 9 ;;\n  info*) echo 27 ;;\nesac\nexit 0\n",
            pruned.display()
        );
        std::fs::write(real.join(tool), script).unwrap();
        std::fs::set_permissions(real.join(tool), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
    (real, pruned)
}

/// `run` mode runs only the stand-in's own fakes: not a tool found ahead of them on PATH, and not a link out of the
/// stand-in's folder.
#[cfg(all(unix, feature = "test-fault"))]
#[test]
fn run_mode_runs_only_the_stand_ins_fakes() {
    let b = Bin::new("coord-clean-run-ahead", 3);
    let root = stand_in::root(&b.dir);
    let (real, pruned) = tools_off_the_stand_in(&b.dir);
    let path = std::env::join_paths([real.clone(), root.join("bin"), "/usr/bin".into(), "/bin".into()]).unwrap();
    let env = [("LOOM_TEST_CLEANUP_LOG", "run"), ("PATH", path.to_str().unwrap())];
    let (code, v, err) = b.json(&["clean", "--apply"], &env);
    assert_eq!(code, 0, "{err}");
    assert_eq!(std::fs::read_to_string(&pruned).unwrap_or_default(), "", "a tool ahead of the fakes: {v}");

    let go = root.join("bin/go");
    std::fs::remove_file(&go).unwrap();
    std::os::unix::fs::symlink(real.join("go"), &go).unwrap();
    let (code, v, err) = b.json(&["clean", "--apply"], &[("LOOM_TEST_CLEANUP_LOG", "run")]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(std::fs::read_to_string(&pruned).unwrap_or_default(), "", "a link out of the stand-in: {v}");
    assert!(stand_in::tools_log(&b.dir).contains("pnpm store prune"), "the stand-in's own fakes ran: {v}");
}

/// A Docker that doesn't answer `docker info` within 5 s is noted, not waited on, and its cache is not pruned.
#[cfg(all(unix, feature = "test-fault"))]
#[test]
fn a_docker_that_does_not_answer_is_skipped_after_five_seconds() {
    let b = Bin::new("coord-clean-docker-hangs", 3);
    let root = stand_in::root(&b.dir);
    stand_in::fake(&root, "docker", "[ \"$1\" = info ] && exec tail -f /dev/null");
    let started = std::time::Instant::now();
    let (code, v, err) = b.json(&["clean", "--apply"], &[]);
    assert_eq!(code, 0, "{err}");
    assert!(started.elapsed() < std::time::Duration::from_secs(30), "{:?}", started.elapsed());
    let docker = caches(&v).into_iter().find(|(n, _)| n == "docker build cache").unwrap();
    assert_eq!(docker.1, "`docker info` gave no answer within 5 s and was stopped", "{v}");
    let pruned = stand_in::cleanup_log(&b.dir);
    assert!(pruned.contains("go clean") && !pruned.contains("builder prune"), "{pruned}");
}

/// A heavy run that starts after the plan keeps every cache: each is checked again right before its prune.
#[cfg(all(unix, feature = "test-fault"))]
#[test]
fn every_cache_checks_again_right_before_its_prune() {
    let b = Bin::new("coord-clean-late-heavy", 3);
    let root = stand_in::root(&b.dir);
    let rows = "4000 1 loom lock run heavy -- cargo test\n4001 4000 cargo test\n";
    let late = format!("[ \"$1\" = --version ] && printf '{rows}' > '{}'", root.join("processes").display());
    stand_in::fake(&root, "pnpm", &late);
    let (code, v, err) = b.json(&["clean", "--apply"], &[]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(stand_in::cleanup_log(&b.dir), "", "{v}");
    let listed = caches(&v);
    assert_eq!(listed.len(), 3, "{v}");
    assert!(listed.iter().all(|(_, s)| s.as_str().is_some_and(|s| s.contains("heavy run pid 4000"))), "{v}");
}

/// A loom a test starts without the stand-in removes nothing and runs no prune, whatever it would clean.
#[cfg(all(unix, feature = "test-fault"))]
#[test]
fn a_loom_started_without_the_stand_in_cleans_nothing() {
    let b = Bin::new("coord-clean-no-stand-in", 3);
    let orphan = b.dir.join("builds/gone-worktree");
    std::fs::create_dir_all(orphan.join("debug")).unwrap();
    let gone = b.dir.join("worktrees/gone-worktree");
    std::fs::write(orphan.join(".loom-worktrees"), format!("{}\n", gone.display())).unwrap();
    age(&orphan);
    let (_, plan, _) = b.json(&["clean"], &[]);
    let items = plan["items"].as_array().unwrap();
    assert!(items.iter().any(|i| i["kind"] == "build" && i["what"] == orphan.display().to_string()), "{plan}");

    let out = b.cmd(&["--json", "clean", "--apply"], &[]).env_remove("LOOM_TEST_CLEANUP_LOG").output().unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(orphan.exists(), "{v}");
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 4, "the build folder and three caches: {v}");
    assert!(items.iter().all(|i| i["error"].as_str().is_some_and(|e| e.contains("test stand-in"))), "{v}");
    let calls = stand_in::tools_log(&b.dir);
    assert!(!calls.contains("prune") && !calls.contains("clean -cache"), "{calls}");
    assert_eq!(stand_in::cleanup_log(&b.dir), "");
}

/// An orphaned build folder goes before a low-disk heavy run only for a loom on the test stand-in.
#[cfg(all(unix, feature = "test-fault"))]
#[test]
fn orphaned_build_folders_go_before_a_heavy_run_only_on_the_stand_in() {
    let b = Bin::new("coord-orphan-stand-in", 3);
    let orphan = b.dir.join("builds/gone-worktree");
    std::fs::create_dir_all(orphan.join("debug")).unwrap();
    let gone = b.dir.join("worktrees/gone-worktree");
    std::fs::write(orphan.join(".loom-worktrees"), format!("{}\n", gone.display())).unwrap();
    let low_disk = b.facts_disk(60.0, 5);
    let heavy_run = |on_stand_in: bool| {
        let mut c = b
            .cmd(&["lock", "run", "heavy", "--local", "--wait", "1s", "--", "true"], &[("LOOM_HOST_FACTS", &low_disk)]);
        if !on_stand_in {
            c.env_remove("LOOM_TEST_CLEANUP_LOG");
        }
        String::from_utf8_lossy(&c.output().unwrap().stderr).into_owned()
    };
    let err = heavy_run(false);
    assert!(orphan.exists(), "off the stand-in it stays: {err}");
    let err = heavy_run(true);
    assert!(!orphan.exists(), "on the stand-in it goes: {err}");
}

/// Dev servers are a lock domain with its own limit (M-540523).
#[cfg(unix)] // Unix commands and process signals in the fixture
#[test]
fn dev_servers_take_a_devserver_slot() {
    let b = Bin::new("coord-devserver", 3);
    let held = |b: &Bin| b.json(&["lock", "list"], &[]).1.as_array().map_or(0, |a| a.len());
    let mut one = b.cmd(&["lock", "run", "devserver", "--", "sleep", "4"], &[]).start();
    let mut two = b.cmd(&["lock", "run", "devserver", "--", "sleep", "4"], &[]).start();
    until("two dev servers", 5, || held(&b) == 2);
    let out = b.cmd(&["lock", "run", "devserver", "--wait", "1s", "--", "true"], &[]).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "a third waits: {err}");
    assert!(err.contains("waiting for devserver"), "{err}");
    assert!(one.wait().unwrap().success() && two.wait().unwrap().success());
}

/// A worktree record whose branch was deleted (or never existed in the clone), or whose patches are
/// all in its base after a rebased merge, no longer warns; a live branch with new work still does.
#[test]
fn deleted_and_landed_branches_take_no_part_in_overlaps() {
    let mut env = Env::new("coord-overlap-landed");
    env.start_session("s1");
    env.start_session("s2");
    let clone = env.dir.join("clones/acme-app");
    std::fs::create_dir_all(&clone).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&clone)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    git(&["init", "-q", "-b", "release"]);
    std::fs::write(clone.join("a.ts"), "base\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "base"]);
    git(&["checkout", "-q", "-b", "landed"]);
    std::fs::write(clone.join("a.ts"), "landed\n").unwrap();
    git(&["commit", "-qam", "landed change"]);
    git(&["checkout", "-q", "release"]);
    git(&["cherry-pick", "landed"]);
    git(&["checkout", "-q", "-b", "live", "release~1"]);
    std::fs::write(clone.join("a.ts"), "live\n").unwrap();
    git(&["commit", "-qam", "live change"]);
    git(&["checkout", "-q", "-b", "other", "release~1"]);
    std::fs::write(clone.join("a.ts"), "other\n").unwrap();
    git(&["commit", "-qam", "other change"]);
    let local = |branch: &str, session: &str| ops::overlap::LocalBranch {
        repo: "acme-app".into(),
        branch: branch.into(),
        base: Some("release".into()),
        files: vec!["a.ts".into()],
        session_id: Some(session.into()),
        head: None,
        at: T0.parse().unwrap(),
    };
    for (b, s) in [("landed", "s1"), ("never-pushed-x", "s1"), ("other", "s2")] {
        env.as_(&human(), |tx, _| ops::overlap::record_local(tx, &local(b, s)));
    }
    assert!(read(&mut env, ops::overlap::find).is_empty(), "landed by content and deleted branches don't overlap");
    env.as_(&human(), |tx, _| ops::overlap::record_local(tx, &local("live", "s1")));
    let found = read(&mut env, ops::overlap::find);
    let pair: BTreeSet<String> = found.iter().flat_map(|o| [o.a.branch.clone(), o.b.branch.clone()]).collect();
    assert_eq!(pair, BTreeSet::from(["live".to_string(), "other".to_string()]), "the real one still warns");
}

/// A subagent its parent resumes after it completed shows as working again at its next tool call, and a
/// new `Work:` line in the resume message moves its run to that item.
#[test]
fn a_resumed_subagent_works_again_and_follows_its_new_item() {
    let mut env = Env::new("coord-resumed");
    let first = env.work("first item");
    let second = env.work("second item");
    env.start_session("s1");
    let run = env.subagent("s1", "ag-5150aa", &first);
    env.as_(&session("s1"), |tx, ctx| ops::run::stop(tx, ctx, &run.id, RunOutcome::Completed, None));
    assert_eq!(env.run(&run.id).exec_state, ExecState::Completed);
    let moved = env.as_(&session("s1"), |tx, ctx| {
        ops::run::rebind_on_message(tx, ctx, "ag-5150aa", &format!("Work: {second}\nNow fix the follow-up."))
    });
    assert!(moved.is_some());
    env.as_(&agent("s1", "ag-5150aa"), |tx, ctx| ops::run::heartbeat(tx, ctx, &run.id));
    assert_eq!(env.run(&run.id).exec_state, ExecState::Completed, "a lease renewer's heartbeat reopens nothing");
    env.as_(&agent("s1", "ag-5150aa"), |tx, ctx| {
        ops::run::heartbeat_from_agent(tx, ctx, &run.id, Some("ag-5150aa"), None, || None)
    });
    let r = env.run(&run.id);
    assert_eq!((r.exec_state, r.work_id.as_deref()), (ExecState::Running, Some(second.as_str())));
    let same = env.as_(&session("s1"), |tx, ctx| ops::run::rebind_on_message(tx, ctx, "ag-5150aa", "keep going"));
    assert!(same.is_none(), "no Work line: the run stays where it is");
}

/// When the weekly window, at its burn rate, runs out before it resets, `next` holds low-priority builder
/// work and says why; a slow burn holds nothing.
#[test]
fn a_usage_forecast_that_runs_out_holds_low_priority_work() {
    let mut env = Env::new("coord-usage-forecast");
    let high = env.work_with(loom::domain::input::WorkCreate {
        title: "ship the fix".into(),
        priority: Some(Priority::High),
        ..Default::default()
    });
    let low = env.work_with(loom::domain::input::WorkCreate {
        title: "tidy the docs".into(),
        priority: Some(Priority::Low),
        ..Default::default()
    });
    let now = env.now();
    let reset = now.plus(std::time::Duration::from_secs(48 * 3600));
    let sample = |ago_h: u64, pct: f64| UsageSample {
        ts: now.minus(std::time::Duration::from_secs(ago_h * 3600)),
        window: "seven_day".into(),
        pct,
        resets_at: Some(reset),
        account: String::new(),
    };
    env.db
        .write(|tx| {
            tx.insert_usage(&sample(6, 70.0))?;
            tx.insert_usage(&sample(0, 82.0))
        })
        .unwrap();
    let n = read(&mut env, |r, ctx| ops::next::next(r, ctx, 10));
    let ids: Vec<&str> = n.items.iter().map(|i| i.work_id.as_str()).collect();
    assert!(ids.contains(&high.as_str()) && !ids.contains(&low.as_str()), "{ids:?}");
    let why = n.usage_hold.unwrap();
    assert!(why.contains("runs out in about 9h") && why.contains("low-priority builder work waits"), "{why}");

    env.db.write(|tx| tx.insert_usage(&UsageSample { pct: 70.5, ..sample(0, 0.0) })).unwrap();
    env.db.write(|tx| tx.insert_usage(&sample(7, 70.0))).unwrap();
    let slow = read(&mut env, |r, ctx| ops::next::next(r, ctx, 10));
    assert!(slow.usage_hold.is_none() && slow.items.iter().any(|i| i.work_id == low), "a slow burn holds nothing");
}

/// `loom resume --all` brings back each stopped run whose worktree is there and clean, and says why the
/// others stay: a dirty worktree, a gone one, a finished item.
#[test]
fn resume_all_brings_back_clean_worktrees_and_says_why_not_for_the_rest() {
    let mut env = Env::new("coord-resume-all");
    let git_dir = |name: &str, dirty: bool| {
        let d = env.dir.join(name);
        std::fs::create_dir_all(&d).unwrap();
        let git = |args: &[&str]| {
            assert!(Command::new("git").arg("-C").arg(&d).args(args).output().unwrap().status.success());
        };
        git(&["init", "-q"]);
        git(&["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "--allow-empty", "-m", "x"]);
        if dirty {
            std::fs::write(d.join("wip.txt"), "x").unwrap();
        }
        d.display().to_string()
    };
    let (clean, dirty) = (git_dir("wt-clean", false), git_dir("wt-dirty", true));
    let gone = env.dir.join("wt-gone").display().to_string();
    env.start_session("s1");
    let mut runs = Vec::new();
    for (title, cwd) in [("clean one", &clean), ("dirty one", &dirty), ("gone one", &gone)] {
        let w = env.work(title);
        let mut input = start(&w);
        input.cwd = Some(cwd.clone());
        let r = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::run::start(tx, ctx, &input)).unwrap().unwrap();
        runs.push(r.id);
    }
    env.advance(30);
    env.as_(&human(), |tx, ctx| ops::run::sweep(tx, ctx));
    let cfg = TEST_CONFIG.replace("ancestors = [\"claude\"]", "ancestors = [\"loom-test-claude\"]");
    std::fs::write(env.dir.join("loom.toml"), cfg).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_loom"))
            .args(args)
            .env("LOOM_DB", env.dir.join("loom.db"))
            .env("LOOM_CONFIG", env.dir.join("loom.toml"))
            .env("LOOM_NOW", env.now().to_string())
            .env_remove("LOOM_SESSION")
            .env_remove("LOOM_AGENT")
            .env_remove("LOOM_ACTOR")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CLAUDECODE")
            .env_remove("CODEX_THREAD_ID")
            .envs(stand_in::envs(&env.dir))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let plan = run(&["--json", "resume", "--all", "--dry-run"]);
    let row = |v: &Value, id: &str| v.as_array().unwrap().iter().find(|r| r["run"] == id).unwrap().clone();
    assert!(row(&plan, &runs[0])["skipped"].is_null() && row(&plan, &runs[0])["resumed"].is_null(), "{plan}");
    assert!(row(&plan, &runs[1])["skipped"].as_str().unwrap().contains("uncommitted changes"));
    assert!(row(&plan, &runs[2])["skipped"].as_str().unwrap().contains("is gone"));
    let done = run(&["--json", "resume", "--all"]);
    assert!(row(&done, &runs[0])["resumed"].is_string(), "{done}");
    assert!(row(&done, &runs[1])["resumed"].is_null());
}

/// `resume --all` checks the worktree a run really worked in (a subagent's recorded cwd is its
/// parent's), resumes one run per item (the newest), never a merged item's, and leaves the new run queued for the
/// builder the caller spawns, with its brief printed, not as a live run with no process behind it.
#[test]
fn resume_all_uses_the_runs_worktree_and_one_run_per_item() {
    let mut env = Env::new("coord-resume-worktree");
    let worktree = env.dir.join("wt-builder");
    std::fs::create_dir_all(&worktree).unwrap();
    let git = |args: &[&str]| {
        assert!(Command::new("git").arg("-C").arg(&worktree).args(args).output().unwrap().status.success());
    };
    git(&["init", "-q"]);
    git(&["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "--allow-empty", "-m", "x"]);
    let parent_dir = env.dir.join("not-a-repo");
    std::fs::create_dir_all(&parent_dir).unwrap();
    env.start_session("s1");
    let (w, merged) = (env.work("twice lost"), env.work("already merged"));
    let mut ids = Vec::new();
    for work in [&w, &w, &merged] {
        let mut input = start(work);
        input.cwd = Some(parent_dir.display().to_string());
        let r = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::run::start(tx, ctx, &input)).unwrap().unwrap();
        let path = worktree.display().to_string();
        env.emit(&session("s1"), Source::Hook, |ctx| {
            ctx.event(ty::WORKTREE_ADDED).run(Some(&r.id)).work(Some(work)).subject(path.as_str())
        });
        ids.push(r.id);
        env.advance(1);
    }
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::WORK_MOVED).work(Some(&merged)).data(json!({"to": "in_review"}))
    });
    env.as_(&human(), |tx, _| {
        let mut m = tx.work(&merged)?.unwrap();
        m.stage = Stage::Merged;
        tx.update_work(&m)
    });
    env.advance(30);
    env.as_(&human(), |tx, ctx| ops::run::sweep(tx, ctx));
    let cfg = TEST_CONFIG.replace("ancestors = [\"claude\"]", "ancestors = [\"loom-test-claude\"]");
    std::fs::write(env.dir.join("loom.toml"), cfg).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_loom"))
        .args(["resume", "--all"])
        .env("LOOM_DB", env.dir.join("loom.db"))
        .env("LOOM_CONFIG", env.dir.join("loom.toml"))
        .env("LOOM_NOW", env.now().to_string())
        .env_remove("LOOM_SESSION")
        .env_remove("LOOM_AGENT")
        .env_remove("LOOM_ACTOR")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CLAUDECODE")
        .env_remove("CODEX_THREAD_ID")
        .envs(stand_in::envs(&env.dir))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(text.contains(&format!("resumed  {} {w}", ids[1])), "the newer run on the item: {text}");
    assert!(text.contains(&format!("skipped  {} {w}", ids[0])), "the older one: {text}");
    assert!(text.contains(&format!("skipped  {} {merged}", ids[2])) && text.contains("merged"), "{text}");
    assert!(text.contains(&format!("Work: {w}")), "the brief to spawn with: {text}");
    let live = env.db.read(|r| r.runs(&RunQuery { states: ops::live_states(), ..Default::default() })).unwrap();
    assert!(!live.iter().any(|r| r.work_id.as_deref() == Some(w.as_str())), "no live run without a process: {live:?}");
    let queued = env.db.read(|r| r.runs(&RunQuery { states: vec![ExecState::Queued], ..Default::default() })).unwrap();
    assert_eq!(queued.iter().filter(|r| r.work_id.as_deref() == Some(w.as_str())).count(), 1);
}

/// REVIEW repro: two heavy runs that both hold a slot while the machine is busy must not wait on each other forever
/// once the machine recovers to where a lone run would start.
#[test]
fn review_two_waiting_heavy_runs_do_not_block_each_other() {
    let b = Bin::new("review-admit-deadlock", 3);
    let facts = b.dir.join("facts.json");
    let write = |load: f64| {
        let f = json!({"free_memory_pct": 40.0, "swap_used_bytes": (6.5 * (1u64 << 30) as f64) as u64,
                       "disk_free_bytes": 50u64 << 30, "load_1m": load, "cpus": 8});
        std::fs::write(&facts, f.to_string()).unwrap();
    };
    write(30.0);
    let f = facts.display().to_string();
    let held = |b: &Bin| b.json(&["lock", "list"], &[]).1.as_array().map_or(0, |a| a.len());
    let one = b
        .cmd(&["lock", "run", "heavy", "--local", "--wait", "12s", "--", "true"], &[("LOOM_HOST_FACTS", &f)])
        .stderr(Stdio::piped())
        .start();
    let two = b
        .cmd(&["lock", "run", "heavy", "--local", "--wait", "12s", "--", "true"], &[("LOOM_HOST_FACTS", &f)])
        .stderr(Stdio::piped())
        .start();
    std::thread::sleep(std::time::Duration::from_millis(800));
    assert_eq!(held(&b), 0, "runs waiting on the machine hold no slot, so neither can block the other");
    write(2.0);
    let a = one.wait_with_output().unwrap();
    let c = two.wait_with_output().unwrap();
    assert_eq!(
        (a.status.code(), c.status.code()),
        (Some(0), Some(0)),
        "both start once the machine recovers: {}\n{}",
        String::from_utf8_lossy(&a.stderr),
        String::from_utf8_lossy(&c.stderr)
    );
}

/// In a `CARGO_TARGET_DIR` shared by worktrees, one run's build can replace `target/debug/loom` while another run
/// tests it. Runs in one target folder take turns, with a heavy slot free, whatever worktree they come from; a run in
/// another folder starts. A run waiting on the target holds no
/// heavy slot and is listed in `loom coord` with what holds it, and only Cargo commands take turns.
#[cfg(unix)] // Unix commands in the fixture
#[test]
fn worktrees_sharing_a_cargo_target_take_turns() {
    let b = Bin::new("coord-target", 3);
    b.measured();
    let ok = b.facts(60.0);
    let repo = |name: &str| {
        let dir = b.dir.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(Command::new("git").args(["init", "-q"]).current_dir(&dir).status().unwrap().success());
        std::fs::canonicalize(dir).unwrap()
    };
    let (one, two) = (repo("wt-one"), repo("wt-two"));
    // A stand-in `cargo` that sleeps for its first argument: a Cargo command without building anything.
    let bin = b.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let cargo = bin.join("cargo");
    std::fs::write(&cargo, "#!/bin/sh\nsleep \"${1:-0}\"\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cargo = cargo.display().to_string();
    // And a stand-in `go`: a program known not to be Cargo.
    let go = bin.join("go");
    std::fs::write(&go, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&go, std::fs::Permissions::from_mode(0o755)).unwrap();
    let go = go.display().to_string();
    let shared = b.dir.join("shared-target").display().to_string();
    let run = |dir: &PathBuf, target: &str, args: &[&str]| {
        let mut c = b.cmd(args, &[("LOOM_HOST_FACTS", ok.as_str()), ("CARGO_TARGET_DIR", target)]);
        c.current_dir(dir);
        c
    };
    let held = |b: &Bin| b.json(&["lock", "list"], &[]).1.as_array().map_or(0, |a| a.len());
    let mut first = run(&one, &shared, &["lock", "run", "heavy", "--local", "--", &cargo, "8"]).start();
    until("the first run's slot", 5, || held(&b) == 1);

    let waiter = run(&two, &shared, &["lock", "run", "heavy", "--local", "--wait", "2s", "--", &cargo, "0"])
        .stderr(Stdio::piped())
        .start();
    until("the waiter in coord", 5, || {
        let coord = b.json(&["coord"], &[]).1;
        coord["machine_waits"].as_array().is_some_and(|w| {
            w.iter()
                .any(|w| w["why"].as_str().unwrap_or("").contains("in use by a heavy run") && w["target_busy"] == true)
        })
    });
    assert_eq!(held(&b), 1, "a run waiting on the target holds no heavy slot");
    let out = waiter.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "another worktree in the same target waits though a slot is free: {err}");
    assert!(err.contains(&format!("in use by a heavy run of {}", one.display())), "it names the worktree: {err}");

    let out =
        run(&two, &shared, &["lock", "run", "heavy", "--local", "--wait", "1s", "--", &go, "test"]).output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "a command known not to be Cargo doesn't take turns: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Cargo inside a shell line still takes turns.
    let script = format!("RUST_BACKTRACE=1 {cargo} 0");
    let out = run(&two, &shared, &["lock", "run", "heavy", "--local", "--wait", "1s", "--", "sh", "-c", &script])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(3),
        "Cargo behind `sh -c` waits its turn: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out =
        run(&one, &shared, &["lock", "run", "heavy", "--local", "--wait", "1s", "--", &cargo, "0"]).output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(3),
        "a second run of the same worktree waits too: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let other = b.dir.join("other-target").display().to_string();
    let out =
        run(&two, &other, &["lock", "run", "heavy", "--local", "--wait", "1s", "--", &cargo, "0"]).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "another folder starts: {}", String::from_utf8_lossy(&out.stderr));

    assert!(first.wait().unwrap().success());
    let out =
        run(&two, &shared, &["lock", "run", "heavy", "--local", "--wait", "2s", "--", &cargo, "0"]).output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "the folder is free once its run ends: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // A heavy run nested in the holder's command builds inside its hold instead of waiting for itself.
    let nested = format!("{} lock run heavy --wait 1s -- {cargo} 0", env!("CARGO_BIN_EXE_loom"));
    let out = run(&one, &shared, &["lock", "run", "heavy", "--local", "--wait", "2s", "--", "sh", "-c", &nested])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "a nested run goes inside the hold: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Runs waiting for one target folder take it in order: an earlier waiter held after it joined the queue (a test
/// pause, outside any transaction) still goes before a later one that asks all the time, so no waiter starves behind
/// faster ones.
#[cfg(all(unix, feature = "test-fault"))]
#[test]
fn waiters_for_a_target_folder_go_in_order() {
    let b = Bin::new("coord-target-order", 3);
    b.measured();
    let ok = b.facts(60.0);
    let dir = git_repo(&b, "wt-order");
    let (order, go, pause) = (b.dir.join("order"), b.dir.join("go"), b.dir.join("first-goes"));
    let body = format!(
        "echo \"$1\" >> {order}\ni=0; if [ \"$1\" = holder ]; then \
         while [ ! -f {go} ] && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done; fi",
        order = order.display(),
        go = go.display()
    );
    let cargo = fake_tool(&b.dir.join("bin"), "cargo", &body);
    let shared = b.dir.join("shared-target").display().to_string();
    let pause_env = pause.display().to_string();
    // Every loom the test starts is released and stopped when it ends, a failed assertion included.
    let mut runs = Reap { kids: Vec::new(), release: vec![go.clone(), pause.clone()] };
    let mut run = |name: &str, paused: bool| {
        let mut env = vec![("LOOM_HOST_FACTS", ok.as_str()), ("CARGO_TARGET_DIR", shared.as_str())];
        if paused {
            env.push(("LOOM_FAULT_PAUSE_QUEUED", pause_env.as_str()));
        }
        let child = b
            .cmd(&["lock", "run", "heavy", "--local", "--wait", "60s", "--", &cargo, name], &env)
            .current_dir(&dir)
            .stderr(Stdio::piped())
            .start();
        let pid = child.id();
        runs.kids.push(child);
        pid
    };
    let waiting = |b: &Bin, pid: u32| {
        let coord = b.json(&["coord"], &[]).1;
        coord["machine_waits"].as_array().is_some_and(|w| w.iter().any(|w| w["pid"] == pid && w["target_busy"] == true))
    };
    run("holder", false);
    until("the holder runs", 10, || std::fs::read_to_string(&order).is_ok_and(|o| o.contains("holder")));
    run("first", true);
    until("the first waiter's place in the queue", 10, || pause.with_extension("waiting").exists());
    let second = run("second", false);
    until("the second waiter", 10, || waiting(&b, second));
    std::fs::write(&go, "").unwrap();
    assert!(runs.kids[0].wait().unwrap().success());
    // The second asks every two seconds meanwhile; the folder still waits for the first.
    std::thread::sleep(std::time::Duration::from_secs(5));
    assert_eq!(std::fs::read_to_string(&order).unwrap(), "holder\n", "the later waiter didn't jump the queue");
    std::fs::write(&pause, "").unwrap();
    let mut finish = |i: usize| {
        let mut err = String::new();
        if let Some(mut e) = runs.kids[i].stderr.take() {
            let _ = std::io::Read::read_to_string(&mut e, &mut err);
        }
        (runs.kids[i].wait().unwrap().code(), err)
    };
    let ((ca, ea), (cc, ec)) = (finish(1), finish(2));
    assert_eq!((ca, cc), (Some(0), Some(0)), "{ea}\n{ec}");
    assert_eq!(std::fs::read_to_string(&order).unwrap(), "holder\nfirst\nsecond\n", "in the order they came");
    assert!(ec.contains("earlier run(s) wait for the Cargo target"), "it says why it waits");
    drop(runs);
    let left = Command::new("pgrep").args(["-f", &b.dir.display().to_string()]).output().unwrap();
    let left = String::from_utf8_lossy(&left.stdout);
    assert!(left.is_empty(), "no loom or command of the test is left: {left}");
}

/// Children a test started: on drop their release files are written and each is stopped, so a failed assertion leaves
/// nothing waiting.
#[cfg(unix)]
struct Reap {
    kids: Vec<common::started::Started>,
    release: Vec<PathBuf>,
}

// The release files go first, then each started loom is stopped as its guard drops.
#[cfg(unix)]
impl Drop for Reap {
    fn drop(&mut self) {
        for f in &self.release {
            let _ = std::fs::write(f, "");
        }
    }
}

/// A heavy run waiting on the machine holds no slot: it never jams the queue for runs that can start.
#[test]
fn a_run_waiting_on_the_machine_holds_no_heavy_slot() {
    let b = Bin::new("coord-wait-no-slot", 3);
    let (ok, low_disk) = (b.facts(60.0), b.facts_disk(60.0, 5));
    let held = |b: &Bin| b.json(&["lock", "list"], &[]).1.as_array().map_or(0, |a| a.len());
    let waiter = b
        .cmd(&["lock", "run", "heavy", "--local", "--wait", "3s", "--", "true"], &[("LOOM_HOST_FACTS", &low_disk)])
        .stderr(Stdio::piped())
        .start();
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(held(&b), 0, "a run waiting on disk holds no lease");
    let out = b
        .cmd(&["lock", "run", "heavy", "--local", "--wait", "1s", "--", "true"], &[("LOOM_HOST_FACTS", &ok)])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let out = waiter.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(3), "the waiter still times out on disk");
    // It says what holds the disk and what can be freed, not only the numbers.
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("Free disk first (") && err.contains("`loom clean` lists the rest"), "{err}");
}

/// A heavy run that needn't be local never waits: when the machine or the slots can't take it now it answers at
/// once with exit 6, to push and let CI test it. Only a `--local` run waits.
#[cfg(unix)] // Unix commands in the fixture
#[test]
fn a_heavy_run_the_machine_cannot_take_goes_to_ci_at_once() {
    let b = Bin::new("coord-ci-first", 3);
    b.measured();
    let (ok, low) = (b.facts(60.0), b.facts(10.0));
    let ci = b.repo("with-ci", true);
    let started = std::time::Instant::now();
    let out = b
        .cmd(&["lock", "run", "heavy", "--wait", "5s", "--", "true"], &[("LOOM_HOST_FACTS", &low)])
        .current_dir(&ci)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(6), "{err}");
    assert!(started.elapsed() < std::time::Duration::from_secs(4), "answered at once, not after its wait: {err}");
    assert!(err.contains("this heavy run did not start: free memory 10% (needs 15%)"), "{err}");
    assert!(err.contains("Push and let CI test it"), "{err}");
    assert!(err.contains("If this repo's CI doesn't run these tests, add --local"), "{err}");
    assert!(err.contains("--wait applies to a run that waits"), "--wait is said to be ignored: {err}");
    assert!(!err.contains("waiting for the machine"), "it never waits: {err}");
    assert_eq!(b.json(&["lock", "list"], &[]).1, json!([]), "it holds nothing");

    let out = b
        .cmd(&["lock", "run", "heavy", "--local", "--wait", "1s", "--", "true"], &[("LOOM_HOST_FACTS", &low)])
        .current_dir(&ci)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "a run that must be local waits: {err}");
    assert!(err.contains("waiting for the machine"), "{err}");

    // With no CI to push to, a heavy run has nowhere else to go: it waits as a local one does.
    let out = b
        .cmd(&["lock", "run", "heavy", "--wait", "1s", "--", "true"], &[("LOOM_HOST_FACTS", &low)])
        .current_dir(b.repo("without-ci", false))
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "a repo without CI waits: {err}");
    assert!(err.contains("waiting for the machine") && !err.contains("let CI test"), "{err}");

    let (code, _, _) = b.json(&["capacity", "set", "heavy", "1"], &[]);
    assert_eq!(code, 0);
    let release = b.dir.join("release");
    let hold = format!("i=0; until [ -f '{}' ] || [ $i -ge 600 ]; do sleep 0.05; i=$((i+1)); done", release.display());
    let mut holder = b
        .cmd(&["lock", "run", "heavy", "--local", "--", "sh", "-c", &hold], &[("LOOM_HOST_FACTS", &ok)])
        .current_dir(&b.dir)
        .start();
    until("the holder's slot", 5, || b.json(&["lock", "list"], &[]).1.as_array().is_some_and(|a| a.len() == 1));
    let started = std::time::Instant::now();
    let out =
        b.cmd(&["lock", "run", "heavy", "--", "true"], &[("LOOM_HOST_FACTS", &ok)]).current_dir(&ci).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(6), "every slot taken: to CI: {err}");
    assert!(started.elapsed() < std::time::Duration::from_secs(4), "{err}");
    assert!(err.contains("every heavy slot is taken"), "{err}");
    std::fs::write(&release, "").unwrap();
    assert!(holder.wait().unwrap().success());
}

/// A run waiting in the queue for a heavy slot holds no other lock: its target folder is free for another run
/// meanwhile, and it takes the folder again once the slot is its.
#[cfg(unix)] // Unix commands in the fixture
#[test]
fn a_run_queued_for_a_slot_holds_no_target_folder() {
    let b = Bin::new("coord-queue-no-target", 3);
    b.measured();
    let (code, _, _) = b.json(&["capacity", "set", "heavy", "1"], &[]);
    assert_eq!(code, 0, "one heavy slot, so the second run queues");
    let ok = b.facts(60.0);
    let repo = |name: &str| {
        let dir = b.dir.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(Command::new("git").args(["init", "-q"]).current_dir(&dir).status().unwrap().success());
        std::fs::canonicalize(dir).unwrap()
    };
    let (one, two) = (repo("wt-one"), repo("wt-two"));
    let (first_target, second_target) =
        (b.dir.join("target-one").display().to_string(), b.dir.join("target-two").display().to_string());
    let run = |dir: &PathBuf, target: &str, args: &[&str]| {
        let mut c = b.cmd(args, &[("LOOM_HOST_FACTS", ok.as_str()), ("CARGO_TARGET_DIR", target)]);
        c.current_dir(dir);
        c
    };
    let release = b.dir.join("release");
    let hold = format!("i=0; until [ -f '{}' ] || [ $i -ge 600 ]; do sleep 0.05; i=$((i+1)); done", release.display());
    let mut holder = run(&one, &first_target, &["lock", "run", "heavy", "--local", "--", "sh", "-c", &hold]).start();
    until("the holder's slot", 5, || b.json(&["lock", "list"], &[]).1.as_array().is_some_and(|a| a.len() == 1));
    let queued = run(&two, &second_target, &["lock", "run", "heavy", "--local", "--wait", "30s", "--", "true"])
        .stderr(Stdio::piped())
        .start();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let out =
        run(&two, &second_target, &["lock", "run", "heavy", "--local", "--wait", "2s", "--", "true"]).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "{err}");
    assert!(!err.contains("in use by a heavy run"), "the queued run kept its target folder: {err}");
    assert!(err.contains("heavy is still held by pid"), "this one got the folder and waited for the slot: {err}");
    std::fs::write(&release, "").unwrap();
    assert!(holder.wait().unwrap().success());
    let out = queued.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0), "it starts once the slot is its: {}", String::from_utf8_lossy(&out.stderr));
}

/// A heavy run that goes to CI is answered within its attempt's bound, however long the database stays busy: it never
/// retries a busy database past it, and its records at the end take one try.
#[cfg(unix)] // Unix commands in the fixture
#[test]
fn a_run_that_goes_to_ci_is_answered_within_its_bound_on_a_busy_database() {
    let b = Bin::new("coord-ci-bound", 3);
    b.measured();
    let ok = b.facts(60.0);
    let ci = b.repo("with-ci", true);
    let lock = loom::store::fault::hold_write_lock(&b.dir.join("data/loom.db")).unwrap();
    let started = std::time::Instant::now();
    let mut run = b
        .cmd(
            &["lock", "run", "heavy", "--", "true"],
            // Any write outside the bound would wait out this budget, well past the test's limit.
            &[("LOOM_HOST_FACTS", &ok), ("LOOM_FAULT_ATTEMPT_MS", "2000"), ("LOOM_BUSY_BUDGET_MS", "20000")],
        )
        .current_dir(&ci)
        .stderr(Stdio::piped())
        .start();
    let bound = std::time::Duration::from_secs(10);
    while run.try_wait().unwrap().is_none() {
        assert!(started.elapsed() < bound, "still waiting on the busy database after {bound:?}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let out = run.wait_with_output().unwrap();
    drop(lock);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(matches!(out.status.code(), Some(3 | 75)), "a busy database, not the machine: {err}");
    assert!(!err.contains("let CI test"), "a busy database never sends a run to CI: {err}");
}

/// Without `--wait`, a run waiting for a slot still has one bound, `[guard] wait`: at it the run leaves the queue and
/// exits 6, saying what it waited for.
#[cfg(unix)] // Unix commands in the fixture
#[test]
fn a_queue_wait_without_wait_ends_at_the_guards_bound() {
    let b = Bin::new("coord-queue-bound", 3);
    let toml = b.dir.join("loom.toml");
    let cfg = std::fs::read_to_string(&toml).unwrap().replace("wait = \"20m\"", "wait = \"2s\"");
    std::fs::write(&toml, cfg).unwrap();
    b.measured();
    let (code, _, _) = b.json(&["capacity", "set", "heavy", "1"], &[]);
    assert_eq!(code, 0, "one heavy slot, so the second run queues");
    let ok = b.facts(60.0);
    let release = b.dir.join("release");
    let hold = format!("i=0; until [ -f '{}' ] || [ $i -ge 600 ]; do sleep 0.05; i=$((i+1)); done", release.display());
    let mut holder = b
        .cmd(&["lock", "run", "heavy", "--local", "--", "sh", "-c", &hold], &[("LOOM_HOST_FACTS", &ok)])
        .current_dir(&b.dir)
        .start();
    until("the holder's slot", 5, || b.json(&["lock", "list"], &[]).1.as_array().is_some_and(|a| a.len() == 1));
    let started = std::time::Instant::now();
    let mut waiter = b
        .cmd(&["lock", "run", "heavy", "--local", "--", "true"], &[("LOOM_HOST_FACTS", &ok)])
        .current_dir(&b.dir)
        .stderr(Stdio::piped())
        .start();
    while waiter.try_wait().unwrap().is_none() {
        assert!(started.elapsed() < std::time::Duration::from_secs(15), "the wait has no bound");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let out = waiter.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(6), "{err}");
    assert!(err.contains("this heavy run did not start: it waited "), "{err}");
    assert!(err.contains("s for heavy is still held by pid"), "what it waited for: {err}");
    assert!(err.contains("until `[guard] wait` (2s) ran out"), "the bound that ended it: {err}");
    let mut db = loom::store::Db::open(&b.dir.join("data/loom.db")).unwrap();
    assert!(loom::store::Store::read(&mut db, |r| r.lock_waits("heavy")).unwrap().is_empty(), "it left the queue");
    std::fs::write(&release, "").unwrap();
    assert!(holder.wait().unwrap().success());
}

/// A run stopped while it waits for a slot leaves the queue at once, and its wait is still counted in Insights.
#[cfg(unix)] // Unix commands and process signals in the fixture
#[test]
fn a_waiter_stopped_by_a_signal_is_counted() {
    use loom::store::Store;
    let b = Bin::new("coord-stopped-waiter", 3);
    b.measured();
    let (code, _, _) = b.json(&["capacity", "set", "heavy", "1"], &[]);
    assert_eq!(code, 0, "one heavy slot, so the second run queues");
    let ok = b.facts(60.0);
    let release = b.dir.join("release");
    let hold = format!("i=0; until [ -f '{}' ] || [ $i -ge 600 ]; do sleep 0.05; i=$((i+1)); done", release.display());
    let mut holder = b
        .cmd(&["lock", "run", "heavy", "--local", "--", "sh", "-c", &hold], &[("LOOM_HOST_FACTS", &ok)])
        .current_dir(&b.dir)
        .start();
    until("the holder's slot", 5, || b.json(&["lock", "list"], &[]).1.as_array().is_some_and(|a| a.len() == 1));
    let mut waiter = b
        .cmd(&["lock", "run", "heavy", "--local", "--", "true"], &[("LOOM_HOST_FACTS", &ok)])
        .current_dir(&b.dir)
        .stderr(Stdio::piped())
        .start();
    let db = b.dir.join("data/loom.db");
    let queued = || loom::store::Db::open(&db).unwrap().read(|r| r.lock_waits("heavy")).unwrap();
    until("the waiter's place in the queue", 5, || !queued().is_empty());
    std::thread::sleep(std::time::Duration::from_millis(1500));
    // SAFETY: kill(2) on our own unreaped child.
    unsafe { libc::kill(waiter.id() as libc::pid_t, libc::SIGTERM) };
    let stopped = std::time::Instant::now();
    while waiter.try_wait().unwrap().is_none() {
        assert!(stopped.elapsed() < std::time::Duration::from_secs(3), "the waiter stops at once");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let out = waiter.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(128 + libc::SIGTERM), "{err}");
    assert!(queued().is_empty(), "it left the queue");
    let held = loom::store::Db::open(&db)
        .unwrap()
        .read(|r| r.events(&loom::store::EventQuery { kinds: vec!["loom.blocked".into()], ..Default::default() }))
        .unwrap();
    let waited = held.iter().find(|e| e.subject.as_deref() == Some("queue")).map(|e| e.data["ms"].as_u64());
    assert!(waited.flatten().is_some_and(|ms| ms >= 1000), "its wait is recorded: {held:?}");
    std::fs::write(&release, "").unwrap();
    assert!(holder.wait().unwrap().success());
}

/// The machine can fill up while a run waits in the queue: on getting its slot it checks again, gives the slot back
/// and starts only once there is room.
#[cfg(unix)] // Unix commands and process signals in the fixture
#[test]
fn a_run_rechecks_the_machine_when_its_slot_comes_up() {
    let b = Bin::new("coord-recheck", 3);
    b.measured();
    let (code, _, _) = b.json(&["capacity", "set", "heavy", "1"], &[]);
    assert_eq!(code, 0, "one heavy slot, so the second run queues");
    let facts = b.dir.join("facts.json");
    write_facts(&facts, 60.0, 1.0, 40);
    let f = facts.display().to_string();
    let first = b
        .cmd(&["lock", "run", "heavy", "--local", "--wait", "20s", "--", "sleep", "2"], &[("LOOM_HOST_FACTS", &f)])
        .current_dir(&b.dir)
        .start();
    until("the first run's slot", 5, || b.json(&["lock", "list"], &[]).1.as_array().is_some_and(|a| a.len() == 1));
    let second = b
        .cmd(&["lock", "run", "heavy", "--local", "--wait", "20s", "--", "true"], &[("LOOM_HOST_FACTS", &f)])
        .current_dir(&b.dir)
        .stderr(Stdio::piped())
        .start();
    std::thread::sleep(std::time::Duration::from_millis(500));
    // Memory fills, not disk: a fall of free disk during the first run would be its measured cost, read again on admit.
    write_facts(&facts, 5.0, 1.0, 40);
    assert!(first.wait_with_output().unwrap().status.success());
    std::thread::sleep(std::time::Duration::from_secs(2));
    write_facts(&facts, 60.0, 1.0, 40);
    let out = second.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    assert!(err.contains("filled up while this run waited for a slot"), "{err}");
}

/// 26 Nov: one Claude account's weekly usage stopped another account's builders (loom read the newest sample of any
/// account). Each sample names its account; a session is stopped only by its own account's usage.
#[test]
fn one_accounts_usage_stops_only_its_own_builders() {
    let mut env = Env::new("coord-usage-accounts");
    env.start_session("s1");
    env.start_session("s2");
    env.as_(&human(), |tx, _| {
        tx.set_session_account("s1", ".claude-acme-a")?;
        tx.set_session_account("s2", ".claude-acme-b")
    });
    env.as_(&session("s1"), |tx, ctx| ops::usage::sample(tx, ctx, "seven_day", 91.0, None, None));
    env.advance(1);
    env.as_(&session("s2"), |tx, ctx| ops::usage::sample(tx, ctx, "seven_day", 46.0, None, None));
    let refused = |env: &mut Env, sid: &str| {
        let now = env.now();
        let cfg = env.cfg.clone();
        env.db
            .read(|r| {
                let ctx = session(sid).resolve(r, &cfg, now, Source::Cli)?;
                ops::capacity::refusal(r, &ctx, None, &[])
            })
            .unwrap()
            .map(|e| e.message)
    };
    let a = refused(&mut env, "s1").expect("account a is over the stop");
    assert!(a.contains("91% (stop at 85%)"), "{a}");
    assert_eq!(refused(&mut env, "s2"), None, "account b at 46% starts builders though a's sample is older");

    let cap = env.as_(&session("s2"), |tx, ctx| ops::capacity::compute(&*tx, ctx));
    let weekly = cap.limits.iter().find(|l| l.name == "model.weekly").unwrap();
    assert_eq!(weekly.load, 46, "the caller's own account");
    let each: Vec<(String, f64, bool)> = cap.accounts.iter().map(|u| (u.account.clone(), u.pct, u.stopped)).collect();
    assert_eq!(
        each,
        vec![(".claude-acme-a".into(), 91.0, true), (".claude-acme-b".into(), 46.0, false)],
        "loom capacity shows each account"
    );
    let st = env.as_(&session("s2"), |tx, ctx| ops::status::status(&*tx, ctx));
    assert_eq!(st.model_weekly_pct, Some(46.0), "the status line reads the session's account");
}

/// A commit is seen by HEAD moving between the hooks, not by what git printed: quiet commits
/// (`-q`, `--quiet`, output thrown away) that weaken tests are recorded with their SHAs; a dry run records nothing.
#[test]
fn r3_s1_quiet_commits_are_seen_by_head_moving() {
    let b = Bin::new("weaken-quiet", 1);
    b.hook(
        "session-start",
        json!({"session_id": "s1", "cwd": "/w", "source": "startup", "hook_event_name": "SessionStart"}),
    );
    let (_, w, _) =
        b.json(&["work", "new", "Totals", "--repo", "acme-engineering", "--type", "feature", "--horizon", "now"], &[]);
    let id = w["work"]["id"].as_str().unwrap().to_string();
    let repo = b.dir.join("repo");
    let git = |args: &[&str]| -> String {
        let out = Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    std::fs::create_dir_all(repo.join("tests")).unwrap();
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "t@example.com"]);
    git(&["config", "user.name", "t"]);
    git(&["checkout", "-q", "-b", &format!("{}-totals", id.to_lowercase())]);
    for f in ["a", "b", "c"] {
        std::fs::write(repo.join(format!("tests/{f}.rs")), "#[test]\nfn t() {\n    assert_eq!(1, 1);\n}\n").unwrap();
    }
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "tests"]);
    let cwd = repo.display().to_string();
    let call = |n: usize, command: &str, run: &dyn Fn()| {
        let input = |event: &str| {
            json!({"session_id": "s1", "cwd": cwd, "hook_event_name": event, "tool_name": "Bash",
                   "tool_use_id": format!("tq-{n}"), "tool_input": {"command": command},
                   "tool_response": {"stdout": "", "stderr": ""}})
        };
        b.hook("pre-bash", input("PreToolUse"));
        run();
        b.hook("post-tool", input("PostToolUse"));
    };
    let weakened = || {
        let (_, v, _) = b.json(
            &[
                "db",
                "query",
                "SELECT json_extract(data, '$.commit') AS c FROM event WHERE type = 'tests.weakened' ORDER BY seq",
            ],
            &[],
        );
        v["rows"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|r| r["c"].as_str().unwrap_or_default().to_string())
            .collect::<Vec<_>>()
    };
    let drop_assert = |f: &str| {
        std::fs::write(repo.join(format!("tests/{f}.rs")), "#[test]\nfn t() {\n}\n").unwrap();
        git(&["add", "."]);
    };
    drop_assert("a");
    call(0, "git commit --dry-run -m x", &|| {
        git(&["commit", "--dry-run", "-m", "x"]);
    });
    assert!(weakened().is_empty(), "a dry run moves no HEAD");
    let mut shas = Vec::new();
    for (n, (f, command, flag)) in [
        ("a", "git commit -q -m drop", "-q"),
        ("b", "git commit --quiet -m drop", "--quiet"),
        ("c", "git commit -m drop > /dev/null", "-q"),
    ]
    .into_iter()
    .enumerate()
    {
        if f != "a" {
            drop_assert(f);
        }
        call(n + 1, command, &|| {
            git(&["commit", flag, "-m", "drop"]);
        });
        shas.push(git(&["rev-parse", "HEAD"]).trim().to_string());
    }
    let got = weakened();
    assert_eq!(got.len(), 3, "{got:?}");
    for (c, sha) in got.iter().zip(&shas) {
        assert!(!c.is_empty() && sha.starts_with(c.as_str()), "{c} names {sha}");
    }
}

/// A background job's commit is judged, and scanned, at the session's first check after it exists, with nothing
/// waiting for the job's end (plan r7 §2.2); each commit is flagged once however many checks follow.
#[test]
fn a_background_commit_is_scanned_once_while_its_job_runs() {
    let b = Bin::new("weaken-background", 1);
    let repo = b.dir.join("repo");
    std::fs::create_dir_all(repo.join("tests")).unwrap();
    let cwd = repo.to_str().unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git").arg("-C").arg(cwd).args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    b.hook(
        "session-start",
        json!({"session_id": "s1", "cwd": cwd, "source": "startup", "hook_event_name": "SessionStart"}),
    );
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "t@example.com"]);
    git(&["config", "user.name", "t"]);
    let test = repo.join("tests/check.rs");
    let other = repo.join("tests/other.rs");
    std::fs::write(&test, "#[test]\nfn check() {\n    assert_eq!(1, 1);\n}\n").unwrap();
    std::fs::write(&other, "#[test]\nfn other() {\n    assert_eq!(1, 1);\n}\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "Add test"]);
    std::fs::write(&test, "#[test]\nfn check() {\n}\n").unwrap();
    git(&["add", "."]);

    let launch = |event: &str| {
        json!({"session_id": "s1", "cwd": cwd, "hook_event_name": event, "tool_name": "Bash",
        "tool_use_id": "commit-tool", "tool_input": {"command": "git commit -q -m drop", "run_in_background": true},
        "tool_response": {"backgroundTaskId": "commit-job"}})
    };
    let poll = |id: &str, status: &str| {
        b.hook(
            "post-tool",
            json!({"session_id": "s1", "cwd": cwd,
        "hook_event_name": "PostToolUse", "tool_name": "TaskOutput", "tool_use_id": format!("poll-{id}-{status}"),
        "tool_input": {"task_id": id}, "tool_response": {"status": status}}),
        )
    };
    let weakened = || {
        b.json(
            &["db", "query", "SELECT json_extract(data, '$.commit') AS sha FROM event WHERE type = 'tests.weakened'"],
            &[],
        )
        .1["rows"]
            .clone()
    };

    b.hook("pre-bash", launch("PreToolUse"));
    b.hook("post-tool", launch("PostToolUse"));
    git(&["commit", "-q", "-m", "drop"]);
    let background = git(&["rev-parse", "HEAD"]);
    poll("unrelated-job", "completed");
    poll("commit-job", "running");
    assert_eq!(weakened(), json!([{"sha": background}]));

    std::fs::write(&other, "#[test]\nfn other() {\n}\n").unwrap();
    git(&["add", "."]);
    let foreground = |event: &str| {
        json!({"session_id": "s1", "cwd": cwd, "hook_event_name": event, "tool_name": "Bash",
        "tool_use_id": "foreground-tool", "tool_input": {"command": "git commit -q -m drop-other"},
        "tool_response": {"stdout": "", "stderr": ""}})
    };
    b.hook("pre-bash", foreground("PreToolUse"));
    git(&["commit", "-q", "-m", "drop-other"]);
    b.hook("post-tool", foreground("PostToolUse"));

    poll("commit-job", "completed");
    poll("commit-job", "completed");
    let rows = weakened();
    let shas: Vec<&str> = rows.as_array().unwrap().iter().map(|r| r["sha"].as_str().unwrap()).collect();
    assert_eq!(shas, vec![background, git(&["rev-parse", "HEAD"])], "one flag per commit, not one per scan");
}

#[test]
fn an_unpolled_background_commit_is_scanned_at_session_end_on_its_own_branch() {
    let b = Bin::new("weaken-background-unpolled", 1);
    let repo = b.dir.join("repo");
    std::fs::create_dir_all(repo.join("tests")).unwrap();
    let cwd = repo.to_str().unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git").arg("-C").arg(cwd).args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    b.hook(
        "session-start",
        json!({"session_id": "s1", "cwd": cwd, "source": "startup", "hook_event_name": "SessionStart"}),
    );
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "t@example.com"]);
    git(&["config", "user.name", "t"]);
    let test = repo.join("tests/check.rs");
    std::fs::write(&test, "#[test]\nfn check() {\n    assert_eq!(1, 1);\n}\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "Add test"]);
    std::fs::write(&test, "#[test]\nfn check() {\n}\n").unwrap();
    git(&["add", "."]);
    let launch = |event: &str| {
        json!({"session_id": "s1", "cwd": cwd, "hook_event_name": event, "tool_name": "Bash",
        "tool_use_id": "commit-tool", "tool_input": {"command": "git commit -q -m drop", "run_in_background": true},
        "tool_response": {"backgroundTaskId": "commit-job"}})
    };
    b.hook("pre-bash", launch("PreToolUse"));
    b.hook("post-tool", launch("PostToolUse"));
    git(&["commit", "-q", "-m", "drop"]);
    let background = git(&["rev-parse", "HEAD"]);
    git(&["checkout", "-q", "-b", "side", "HEAD~1"]);

    b.hook("session-end", json!({"session_id": "s1", "reason": "other", "hook_event_name": "SessionEnd"}));
    let (_, rows, _) = b.json(
        &["db", "query", "SELECT json_extract(data, '$.commit') AS sha FROM event WHERE type = 'tests.weakened'"],
        &[],
    );
    assert_eq!(
        rows["rows"],
        json!([{"sha": background}]),
        "the job's commit is flagged though its end was never polled"
    );
    let (_, left, _) = b.json(&["db", "query", "SELECT key FROM meta WHERE key LIKE 'hook.background_head.%'"], &[]);
    assert_eq!(left["rows"], json!([]));
}

/// Committing and pushing in one call still shows the weakening: commits already on a remote
/// are left out as the remote stood before the command, not after its push.
#[test]
fn r4_s1_commit_and_push_in_one_call_is_still_scanned() {
    let b = Bin::new("weaken-push", 1);
    b.hook(
        "session-start",
        json!({"session_id": "s1", "cwd": "/w", "source": "startup", "hook_event_name": "SessionStart"}),
    );
    let (_, w, _) =
        b.json(&["work", "new", "Totals", "--repo", "acme-engineering", "--type", "feature", "--horizon", "now"], &[]);
    let id = w["work"]["id"].as_str().unwrap().to_string();
    let (bare, repo) = (b.dir.join("remote.git"), b.dir.join("repo"));
    let git = |dir: &PathBuf, args: &[&str]| -> String {
        let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    std::fs::create_dir_all(repo.join("tests")).unwrap();
    git(&b.dir, &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()]);
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.email", "t@example.com"]);
    git(&repo, &["config", "user.name", "t"]);
    git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    let branch = format!("{}-totals", id.to_lowercase());
    git(&repo, &["checkout", "-q", "-b", &branch]);
    std::fs::write(repo.join("tests/a.rs"), "#[test]\nfn t() {\n    assert_eq!(1, 1);\n}\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "tests"]);
    git(&repo, &["push", "-q", "-u", "origin", &branch]);
    std::fs::write(repo.join("tests/a.rs"), "#[test]\nfn t() {\n}\n").unwrap();
    git(&repo, &["add", "."]);
    let command = "git commit -q -m drop && git push -q origin HEAD";
    let input = |event: &str| {
        json!({"session_id": "s1", "cwd": repo.display().to_string(), "hook_event_name": event, "tool_name": "Bash",
               "tool_use_id": "tp-1", "tool_input": {"command": command}, "tool_response": {"stdout": "", "stderr": ""}})
    };
    b.hook("pre-bash", input("PreToolUse"));
    git(&repo, &["commit", "-q", "-m", "drop"]);
    git(&repo, &["push", "-q", "origin", "HEAD"]);
    b.hook("post-tool", input("PostToolUse"));
    let sha = git(&repo, &["rev-parse", "HEAD"]).trim().to_string();
    let (_, v, _) = b.json(
        &["db", "query", "SELECT json_extract(data, '$.commit') AS c FROM event WHERE type = 'tests.weakened'"],
        &[],
    );
    let rows = v["rows"].as_array().cloned().unwrap_or_default();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(sha.starts_with(rows[0]["c"].as_str().unwrap_or("-")), "{rows:?} names {sha}");
}

/// Commits a command fetched are not its own. A fetch and merge of an upstream commit that
/// weakens tests (committed before the command started) is not put on this item; the command's own commits are.
#[test]
fn r5_fetched_upstream_commits_are_not_attributed() {
    let b = Bin::new("weaken-fetch", 1);
    b.hook(
        "session-start",
        json!({"session_id": "s1", "cwd": "/w", "source": "startup", "hook_event_name": "SessionStart"}),
    );
    let (_, w, _) =
        b.json(&["work", "new", "Totals", "--repo", "acme-engineering", "--type", "feature", "--horizon", "now"], &[]);
    let id = w["work"]["id"].as_str().unwrap().to_string();
    let (bare, repo, other) = (b.dir.join("remote.git"), b.dir.join("repo"), b.dir.join("other"));
    let git = |dir: &PathBuf, args: &[&str], env: &[(&str, &str)]| -> String {
        let mut c = Command::new("git");
        c.arg("-C").arg(dir).args(args);
        for (k, v) in env {
            c.env(k, v);
        }
        String::from_utf8_lossy(&c.output().unwrap().stdout).into_owned()
    };
    let ident = |dir: &PathBuf| {
        git(dir, &["config", "user.email", "t@example.com"], &[]);
        git(dir, &["config", "user.name", "t"], &[]);
    };
    std::fs::create_dir_all(repo.join("tests")).unwrap();
    git(&b.dir, &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()], &[]);
    git(&repo, &["init", "-q", "-b", "main"], &[]);
    ident(&repo);
    git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()], &[]);
    std::fs::write(repo.join("tests/a.rs"), "#[test]\nfn t() {\n    assert_eq!(1, 1);\n}\n").unwrap();
    git(&repo, &["add", "."], &[]);
    git(&repo, &["commit", "-q", "-m", "tests"], &[]);
    git(&repo, &["push", "-q", "-u", "origin", "main"], &[]);
    // A teammate removes the assertion upstream, before this session's command starts.
    git(&b.dir, &["clone", "-q", bare.to_str().unwrap(), other.to_str().unwrap()], &[]);
    ident(&other);
    std::fs::write(other.join("tests/a.rs"), "#[test]\nfn t() {\n}\n").unwrap();
    git(&other, &["add", "."], &[]);
    let old = [("GIT_COMMITTER_DATE", "2020-01-01T00:00:00Z"), ("GIT_AUTHOR_DATE", "2020-01-01T00:00:00Z")];
    git(&other, &["commit", "-q", "-m", "upstream drop"], &old);
    git(&other, &["push", "-q", "origin", "main"], &[]);
    git(&repo, &["checkout", "-q", "-b", &format!("{}-totals", id.to_lowercase())], &[]);
    std::fs::write(repo.join("notes.txt"), "mine").unwrap();
    git(&repo, &["add", "."], &[]);
    git(&repo, &["commit", "-q", "-m", "mine"], &[]);
    let command = "git fetch -q origin && git merge -q --no-edit origin/main";
    let input = |event: &str| {
        json!({"session_id": "s1", "cwd": repo.display().to_string(), "hook_event_name": event, "tool_name": "Bash",
               "tool_use_id": "tf-1", "tool_input": {"command": command}, "tool_response": {"stdout": "", "stderr": ""}})
    };
    b.hook("pre-bash", input("PreToolUse"));
    git(&repo, &["fetch", "-q", "origin"], &[]);
    git(&repo, &["merge", "-q", "--no-edit", "origin/main"], &[]);
    b.hook("post-tool", input("PostToolUse"));
    assert_ne!(git(&repo, &["rev-list", "--count", "HEAD"], &[]).trim(), "2", "the merge brought the upstream commit");
    let (_, v, _) = b.json(&["db", "query", "SELECT count(*) AS n FROM event WHERE type = 'tests.weakened'"], &[]);
    assert_eq!(v["rows"][0]["n"].as_i64(), Some(0), "the upstream weakening isn't this item's: {v}");
}

/// The owner sees a call's questions together or not at all: one that lacks context or repeats an earlier question
/// refuses the whole call, says which to fix and that the others were fine, and records nothing. A question that only
/// names an earlier decision is asked, linked to it, and its origin is loom's to record.
#[test]
fn a_question_box_batch_with_a_bad_question_is_refused_whole() {
    let b = Bin::new("coord-ask-batch", 1);
    b.hook(
        "session-start",
        json!({"session_id": "s1", "cwd": "/w", "source": "startup", "hook_event_name": "SessionStart"}),
    );
    let opts = json!([{"label": "Clean", "description": "frees 9 GB; the next build takes 4 minutes longer"},
                      {"label": "Leave", "description": "nothing changes; the disk stays at 9 GB free"}]);
    let long = "The build cache on this laptop holds 9 GB and the disk has 9 GB free, so the next large build may \
                fail before it ends. Should the cache be cleaned now, before the release build starts this afternoon?";
    let ask = |id: &str, questions: Value| {
        b.hook(
            "pre-ask",
            json!({"session_id": "s1", "cwd": "/w", "hook_event_name": "PreToolUse",
            "tool_name": "AskUserQuestion", "tool_use_id": id, "tool_input": {"questions": questions}}),
        )["hookSpecificOutput"]
            .clone()
    };
    let decisions = || b.json(&["db", "query", "SELECT count(*) AS n FROM decision"], &[]).1["rows"][0]["n"].as_i64();
    let refused = |h: &Value, want: &[&str]| {
        assert_eq!(h["permissionDecision"], "deny", "{h}");
        assert!(h.get("updatedInput").is_none(), "{h}");
        let why = h["permissionDecisionReason"].as_str().unwrap();
        for w in want {
            assert!(why.contains(w), "{w}: {why}");
        }
    };
    let first = ask("t1", json!([{"question": long, "header": "Disk", "options": opts}]));
    let note = first["additionalContext"].as_str().unwrap_or_default().to_string();
    assert!(note.contains("recorded this as D-1"), "no origin needed, loom records it: {first}");
    let (code, _, out) = b.json(&["decide", "answer", "D-1", "Clean"], &[]);
    assert_eq!(code, 0, "{out}");

    // One question too short, the other complete.
    let other = "Unlike D-1 about the cache, the release notes for the landing site still mention the old price. \
                 Should they be updated to the new price before the tag goes out this afternoon?";
    let notes = json!({"question": other, "header": "Notes", "options": [
        {"label": "Update", "description": "the notes show the new price"},
        {"label": "Keep", "description": "the notes keep the old price"}]});
    let h = ask("t2", json!([{"question": "Clean it?", "header": "Disk", "options": opts}, notes]));
    refused(&h, &["\"Clean it?\": context", "other 1 question(s) were fine"]);
    assert_eq!(decisions(), Some(1), "nothing recorded for a call that was not shown");

    // One question repeats another session's open decision, alone or beside a short one.
    b.hook(
        "session-start",
        json!({"session_id": "s2", "cwd": "/w", "source": "startup", "hook_event_name": "SessionStart"}),
    );
    let drill = "The staging backup from last night failed twice with a disk quota error, so tonight's restore drill \
                 has no fresh copy to use. Should the drill move to tomorrow morning instead?";
    let drill = json!({"question": drill, "header": "Drill", "options": [
        {"label": "Move", "description": "the drill runs tomorrow at nine on a fresh backup"},
        {"label": "Keep", "description": "the drill runs tonight on the copy from two days ago"}]});
    let asked = b.hook(
        "pre-ask",
        json!({"session_id": "s2", "cwd": "/w", "hook_event_name": "PreToolUse",
        "tool_name": "AskUserQuestion", "tool_use_id": "o1", "tool_input": {"questions": [drill]}}),
    );
    assert!(asked["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("D-2"), "{asked}");
    let h = ask("t3", json!([drill, notes]));
    refused(&h, &["\"The staging backup", "D-2", "other 1 question(s) were fine"]);
    let h = ask("t4", json!([drill, notes, {"question": "Clean it?", "header": "Disk", "options": opts}]));
    refused(&h, &["\"Clean it?\": context", "\"The staging backup", "other 1 question(s) were fine"]);
    let h = ask("t5", json!([{"question": "Clean it?", "header": "Disk", "options": opts}]));
    refused(&h, &["\"Clean it?\": context"]);
    assert!(!h["permissionDecisionReason"].as_str().unwrap().contains("were fine"), "there was no other: {h}");
    assert_eq!(decisions(), Some(2));
    // The refusal says the answer will reach the session, so it waits on that decision.
    let waits = |who: &str| {
        let q = format!(
            "SELECT count(*) AS n FROM event WHERE type='decision.waiting' AND decision_id='D-2' AND session_id='{who}'"
        );
        b.json(&["db", "query", &q], &[]).1["rows"][0]["n"].as_i64()
    };
    assert_eq!(waits("s1"), Some(1));
    b.hook(
        "session-start",
        json!({"session_id": "s3", "cwd": "/w", "source": "startup", "hook_event_name": "SessionStart"}),
    );
    let short = json!({"question": "Clean it?", "header": "Disk", "options": opts});
    let h = b.hook(
        "pre-ask",
        json!({"session_id": "s3", "cwd": "/w", "hook_event_name": "PreToolUse",
        "tool_name": "AskUserQuestion", "tool_use_id": "o2", "tool_input": {"questions": [drill, short]}}),
    );
    refused(&h["hookSpecificOutput"], &["\"Clean it?\": context", "\"The staging backup"]);
    assert_eq!((waits("s3"), decisions()), (Some(1), Some(2)), "it waits for D-2's answer, and asks nothing itself");

    // The good one alone is asked, linked to the decision it names; `allow` comes only with the owner's answer,
    // keyed by the question as the call gave it, spacing and all, since that is the text it is looked up by.
    let spaced = format!("  {other} ");
    let call = json!([{"question": spaced, "header": "Notes", "options": notes["options"]}]);
    let h = ask("t6", call.clone());
    let note = h["additionalContext"].as_str().unwrap();
    assert!(h.get("permissionDecision").is_none(), "shown as it was given: {h}");
    assert!(note.contains("D-3") && note.contains("names D-1") && note.contains("linked"), "{note}");
    let (code, _, said) = b.json(&["decide", "answer", "D-3", "Update"], &[]);
    assert_eq!(code, 0, "{said}");
    let h = ask("t7", call);
    assert_eq!(h["permissionDecision"], "allow", "{h}");
    assert_eq!(h["updatedInput"]["answers"], json!({spaced: "Update"}), "keyed as asked: {h}");
}

/// The pre-bash guard refuses a sleep, a CI watch and a second look at the same CI with nothing pushed, names the
/// wait to arm instead, and records each refusal for the M1 count.
#[test]
fn polling_is_refused_and_names_the_wait_to_arm() {
    let b = Bin::new("poll-guard", 2);
    b.hook(
        "session-start",
        json!({"session_id": "s1", "cwd": "/w", "source": "startup", "hook_event_name": "SessionStart"}),
    );
    let bash = |hook: &str, event: &str, tool: &str, command: &str| {
        b.hook(
            hook,
            json!({"session_id": "s1", "cwd": "/w", "hook_event_name": event, "tool_name": "Bash",
            "tool_use_id": tool, "tool_input": {"command": command}, "tool_response": {"stdout": ""}}),
        )
    };
    let refused = |out: &Value| {
        let out = &out["hookSpecificOutput"];
        (out["permissionDecision"] == "deny").then(|| out["permissionDecisionReason"].as_str().unwrap().to_string())
    };
    let why = refused(&bash("pre-bash", "PreToolUse", "t1", "until false; do sleep 10; done")).expect("sleep");
    assert!(why.contains("loom wait ci <repo>#<n>") && why.contains("background"), "{why}");
    assert!(refused(&bash("pre-bash", "PreToolUse", "t2", "gh pr checks 12 --watch")).is_some(), "a watch");

    let read = "gh pr checks 12 --repo acme/acme-app";
    assert_eq!(refused(&bash("pre-bash", "PreToolUse", "t3", read)), None, "a first look");
    bash("post-tool", "PostToolUse", "t3", read);
    let again = refused(&bash("pre-bash", "PreToolUse", "t4", read)).expect("the same look, nothing pushed");
    assert!(again.contains("nothing has moved it since"), "{again}");

    let m1 = || {
        let (_, report, _) = b.json(&["replay", "measure", "--from", "2026-11-01", "--to", "2026-11-05"], &[]);
        report["measures"].as_array().unwrap().iter().find(|m| m["id"] == "M1").unwrap().clone()
    };
    let guarded = m1();
    assert_eq!((guarded["parts"]["refused"].as_u64(), guarded["with_rules"].as_u64()), (Some(3), Some(3)), "{guarded}");

    // Review S64: a call with no session was never judged, so the window is no longer one the guard covered.
    let unjudged = json!({"cwd": "/w", "hook_event_name": "PostToolUse", "tool_name": "Bash",
        "tool_use_id": "t5", "tool_input": {"command": "ls"}, "tool_response": {"stdout": ""}});
    b.hook("post-tool", unjudged);
    assert_eq!(m1()["with_rules"], Value::Null, "an unjudged call leaves the rule's count unknown");
}

/// The guard keys a read by its repository and the state it reads, as `loom replay` does: a head lookup and a first
/// CI read are two looks, and #12 in another directory is another PR. `--watch=<v>` is read by its value, a run list
/// read again is a poll, and only a recorded push that moved a ref, or the fire of one of the run's CI or head waits,
/// makes the next read a first look again: an answered ask tells nothing about CI (review S58).
#[test]
fn the_guard_reads_each_facet_once_and_forgets_only_on_a_real_push_or_a_state_wait() {
    let b = Bin::new("poll-facets", 2);
    b.hook(
        "session-start",
        json!({"session_id": "s1", "cwd": "/w", "source": "startup", "hook_event_name": "SessionStart"}),
    );
    let call = |hook: &str, event: &str, tool: &str, cwd: &str, command: &str, stdout: &str| {
        b.hook(
            hook,
            json!({"session_id": "s1", "cwd": cwd, "hook_event_name": event, "tool_name": "Bash",
            "tool_use_id": tool, "tool_input": {"command": command}, "tool_response": {"stdout": stdout}}),
        )
    };
    let refused = |tool: &str, cwd: &str, command: &str| {
        let out = call("pre-bash", "PreToolUse", tool, cwd, command, "");
        out["hookSpecificOutput"]["permissionDecision"] == "deny"
    };
    let ran = |tool: &str, cwd: &str, command: &str, stdout: &str| {
        assert!(!refused(tool, cwd, command), "{command} in {cwd} is a first look");
        call("post-tool", "PostToolUse", tool, cwd, command, stdout);
    };
    ran("t1", "/w/app", "gh pr view 12 --json headRefOid", "");
    ran("t2", "/w/app", "gh pr checks 12", "");
    ran("t3", "/w/api", "gh pr checks 12", "");
    assert!(refused("t4", "/w/app", "gh pr checks 12"), "the same checks, nothing pushed");
    assert!(refused("t5", "/w/app", "gh pr checks 12 --watch=true"), "a watch by its value");
    ran("t6", "/w/app", "gh run list --json status,conclusion", "");
    assert!(refused("t7", "/w/app", "gh run list --json status,conclusion"), "workflow state read again");

    ran("t8", "/w/app", "git push --dry-run origin item-1-x", "   1a2b3c4..5d6e7f8  item-1-x -> item-1-x\n");
    assert!(refused("t9", "/w/app", "gh pr checks 12"), "a dry run moved nothing");
    ran("t10", "/w/app", "git push origin item-1-x", "   1a2b3c4..5d6e7f8  item-1-x -> item-1-x\n");
    ran("t11", "/w/app", "gh pr checks 12", "");

    let s1 = [("LOOM_SESSION", "s1")];
    let ask = ["decide", "ask", "From Shiro: which region?", "east or west", "the deploy", "--situation", "x"];
    let (code, d, err) = b.json(&ask, &s1);
    assert_eq!(code, 0, "{err}");
    let d = d["id"].as_str().unwrap().to_string();
    let (code, _, err) = b.json(&["wait", "ask", &d, "--detach"], &s1);
    assert_eq!(code, 0, "{err}");
    assert!(refused("t12", "/w/app", "gh pr checks 12"));
    assert_eq!(b.json(&["decide", "answer", &d, "east"], &[]).0, 0);
    assert_eq!(b.json(&["inbox", "--session", "s1"], &s1).0, 0, "the inbox read settles the wait");
    assert!(refused("t13", "/w/app", "gh pr checks 12"), "an ask's answer moved nothing CI shows");

    // Review S33: another session's push moves the head under s1's reads.
    b.hook("session-start", json!({"session_id": "s2", "cwd": "/w", "source": "startup", "hook_event_name": "SessionStart"}));
    b.hook("post-tool", json!({"session_id": "s2", "cwd": "/w/app", "hook_event_name": "PostToolUse", "tool_name": "Bash",
        "tool_use_id": "u1", "tool_input": {"command": "git push origin item-1-x"},
        "tool_response": {"stdout": "   5d6e7f8..9a8b7c6  item-1-x -> item-1-x\n"}}));
    ran("t15", "/w/app", "gh pr checks 12", "");
}

/// Each Claude account runs up to 4 builders, every pool together, whether or not it has a pool
/// of its own: the owner's `builders` ceiling (here 12) or a pool's own limit (here 6) lowers it, never raises it.
#[test]
fn each_account_runs_at_most_four_builders_in_any_pool() {
    use ops::capacity::{Change, Pool, PoolConfig};
    let mut env = Env::new("coord-account-four");
    for s in ["a1", "b1"] {
        env.start_session(s);
    }
    env.as_(&human(), |tx, _| {
        tx.set_session_account("a1", ".claude-a")?;
        tx.set_session_account("b1", ".claude-b")
    });
    env.as_(&human(), |tx, ctx| ops::capacity::set(tx, ctx, Change::Builders(12), None));
    let refused = |env: &mut Env, sid: &str| {
        let now = env.now();
        let cfg = env.cfg.clone();
        env.db
            .read(|r| {
                let ctx = session(sid).resolve(r, &cfg, now, Source::Cli)?;
                ops::capacity::refusal(r, &ctx, None, &[])
            })
            .unwrap()
            .map(|e| e.message)
    };
    for n in 0..4 {
        let w = env.work(&format!("a {n}"));
        env.builder("a1", &w).unwrap();
    }
    let a = refused(&mut env, "a1").expect("account a runs 4 builders");
    assert!(a.contains("builders 4/4 (up to 4 builders per account, 1 account(s) here)"), "{a}");
    assert_eq!(refused(&mut env, "b1"), None, "account b runs none, in the same shared pool");
    let w = env.work("a five");
    assert_eq!(env.builder("a1", &w).unwrap_err().exit, 4, "a fifth builder of account a is refused at capacity");

    let pool = PoolConfig { sessions: vec!["account:.claude-b".into()], builders: 6, exempt: vec![] };
    env.as_(&human(), |tx, ctx| ops::capacity::set(tx, ctx, Change::Pool("b".into(), pool), None));
    let now = env.now();
    let cfg = env.cfg.clone();
    let limit = env
        .db
        .read(|r| {
            let ctx = session("b1").resolve(r, &cfg, now, Source::Cli)?;
            Pool::Named("b".into()).limit(r, &ctx)
        })
        .unwrap();
    assert_eq!(limit, Some(4), "a pool of 6 for one account still takes 4");
    for n in 0..4 {
        let w = env.work(&format!("b {n}"));
        env.builder("b1", &w).unwrap();
    }
    assert!(refused(&mut env, "b1").is_some(), "the fifth waits");

    // An account split over two pools still runs 4 in all: a2 shares account a with a1 but sits in a pool of its own.
    env.start_session("a2");
    env.as_(&human(), |tx, _| tx.set_session_account("a2", ".claude-a"));
    env.as_(&session("a2"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "Aoi"));
    let pool = PoolConfig { sessions: vec!["Aoi".into()], builders: 6, exempt: vec![] };
    env.as_(&human(), |tx, ctx| ops::capacity::set(tx, ctx, Change::Pool("a-side".into(), pool), None));
    let a2 = refused(&mut env, "a2").expect("account a already runs 4 in the shared pool");
    assert!(a2.contains("builders on account .claude-a 4/4 (each account"), "{a2}");
}

// ---- Turns in a shared target folder ----

#[cfg(unix)]
fn fake_tool(dir: &std::path::Path, name: &str, body: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p.display().to_string()
}

#[cfg(unix)]
fn git_repo(b: &Bin, name: &str) -> PathBuf {
    let dir = b.dir.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    assert!(Command::new("git").args(["init", "-q"]).current_dir(&dir).status().unwrap().success());
    std::fs::canonicalize(dir).unwrap()
}

/// Worktrees sharing a target folder take turns only when loom itself was given CARGO_TARGET_DIR. A shared
/// folder set inside the command (`env CARGO_TARGET_DIR=…`, a wrapper script's `export`) is never held: the second
/// worktree's build would start while the first one's run uses the folder.
#[cfg(unix)]
#[test]
fn a_shared_target_set_inside_the_command_takes_turns() {
    let b = Bin::new("turns-env", 3);
    let ok = b.facts(60.0);
    let (one, two) = (git_repo(&b, "wt-one"), git_repo(&b, "wt-two"));
    let cargo = fake_tool(
        &b.dir.join("bin"),
        "cargo",
        "mkdir -p \"$CARGO_TARGET_DIR\"; touch \"$CARGO_TARGET_DIR/ran-$$\"; sleep \"${1:-0}\"",
    );
    let shared = b.dir.join("shared-target").display().to_string();
    let given = format!("CARGO_TARGET_DIR={shared}");
    let held = |b: &Bin| b.json(&["lock", "list"], &[]).1.as_array().map_or(0, |a| a.len());
    let mut first = b
        .cmd(
            &["lock", "run", "heavy", "--local", "--", "env", &given, &cargo, "8"],
            &[("LOOM_HOST_FACTS", ok.as_str())],
        )
        .current_dir(&one)
        .start();
    until("the first run's slot", 5, || held(&b) == 1);
    let out = b
        .cmd(
            &["lock", "run", "heavy", "--local", "--wait", "2s", "--", "env", &given, &cargo, "0"],
            &[("LOOM_HOST_FACTS", ok.as_str())],
        )
        .current_dir(&two)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    let _ = first.kill();
    let _ = first.wait();
    assert_eq!(
        out.status.code(),
        Some(3),
        "another worktree's build in the same shared folder must wait its turn: {err}"
    );
}

/// `playwright` is "known not to be Cargo", so it never takes turns, but loom's own e2e suite runs
/// `$CARGO_TARGET_DIR/debug/loom`: another worktree's build would replace that binary under it.
#[cfg(unix)]
#[test]
fn a_test_runner_that_runs_the_targets_binary_takes_turns() {
    let b = Bin::new("turns-pw", 3);
    let ok = b.facts(60.0);
    let (one, two) = (git_repo(&b, "wt-one"), git_repo(&b, "wt-two"));
    let bin = b.dir.join("bin");
    let cargo = fake_tool(&bin, "cargo", "sleep \"${1:-0}\"");
    // Stands for `npx playwright test` in web/: it runs $CARGO_TARGET_DIR/debug/loom (web/tests/e2e/loom.ts).
    let playwright = fake_tool(&bin, "playwright", "test -n \"$CARGO_TARGET_DIR\"");
    let shared = b.dir.join("shared-target").display().to_string();
    let env = [("LOOM_HOST_FACTS", ok.as_str()), ("CARGO_TARGET_DIR", shared.as_str())];
    let held = |b: &Bin| b.json(&["lock", "list"], &[]).1.as_array().map_or(0, |a| a.len());
    let mut first = b.cmd(&["lock", "run", "heavy", "--local", "--", &cargo, "8"], &env).current_dir(&one).start();
    until("the first run's slot", 5, || held(&b) == 1);
    let out = b
        .cmd(&["lock", "run", "heavy", "--local", "--wait", "2s", "--", &playwright, "test"], &env)
        .current_dir(&two)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    let _ = first.kill();
    let _ = first.wait();
    assert_eq!(
        out.status.code(),
        Some(3),
        "e2e over the shared folder's binary must wait for the other worktree's build: {err}"
    );
}

/// A heavy run with no `CARGO_TARGET_DIR` builds into its repo's shared folder: every worktree of the repo gets the
/// same one, named by the repo, its git folder and the toolchain, with `CARGO_INCREMENTAL=0`. A folder the caller
/// gives is kept, as an absolute path; one inside the worktree that no other worktree uses keeps its compiler cache.
#[cfg(unix)]
#[test]
fn a_repos_worktrees_build_into_one_shared_folder_without_a_compiler_cache() {
    let b = Bin::new("shared-folder", 3);
    let ok = b.facts(60.0);
    let main = git_repo(&b, "acme-app");
    let git = |args: &[&str]| assert!(Command::new("git").args(args).current_dir(&main).status().unwrap().success());
    std::fs::write(main.join("Cargo.toml"), "[package]\nname = \"acme-app\"\n").unwrap();
    git(&["add", "Cargo.toml"]);
    git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "init"]);
    let wt = b.dir.join("wt-feature");
    git(&["worktree", "add", "-q", "-b", "feature", &wt.display().to_string()]);
    let wt = std::fs::canonicalize(wt).unwrap();
    std::fs::write(main.join(".git/info/exclude"), "seen\nown\n").unwrap();
    let bin = b.dir.join("bin");
    fake_tool(&bin, "cargo", "echo \"$CARGO_TARGET_DIR ${CARGO_INCREMENTAL:-unset}\" > seen");
    // No rustc beside this cargo: the toolchain reads as `rust`.
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let seen = |dir: &std::path::Path, given: Option<&str>| {
        let mut env = vec![("LOOM_HOST_FACTS", ok.as_str()), ("PATH", path.as_str())];
        if let Some(g) = given {
            env.push(("CARGO_TARGET_DIR", g));
        }
        let out = b
            .cmd(&["lock", "run", "heavy", "--local", "--fresh", "--", "cargo", "test"], &env)
            .current_dir(dir)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
        std::fs::read_to_string(dir.join("seen")).unwrap().trim().to_string()
    };
    let one = seen(&main, None);
    let (folder, incremental) = one.split_once(' ').unwrap();
    let name = std::path::Path::new(folder).file_name().unwrap().to_string_lossy().into_owned();
    assert!(folder.starts_with(&b.dir.join("builds").display().to_string()), "under scheduler.target_root: {one}");
    assert!(
        name.starts_with("acme-app-") && name.ends_with("-rust") && name.len() == "acme-app-".len() + 8 + 5,
        "{name}"
    );
    assert_eq!(incremental, "0");
    assert!(std::path::Path::new(folder).join(".loom-target").exists(), "marked as the folder loom made");
    // A workspace build the main clone left: another worktree's sources may be older and differ, so it is built again.
    let fp = std::path::Path::new(folder).join("debug/.fingerprint/acme-app-0123456789abcdef");
    let plant = || {
        std::fs::create_dir_all(&fp).unwrap();
        std::fs::write(fp.join("lib-acme_app"), "fp").unwrap();
    };
    plant();
    std::fs::write(std::path::Path::new(folder).join(".loom-crates"), "acme-app\nacme_app\n").unwrap();
    std::fs::write(wt.join("lib.rs"), "pub fn f() {}\n").unwrap();
    assert_eq!(seen(&wt, None), one, "another worktree of the repo shares the folder");
    assert!(!fp.exists(), "the other worktree's workspace build is not taken for this one's");
    // The same files in another worktree are still another build: it carries that worktree's path.
    plant();
    std::fs::write(main.join("lib.rs"), "pub fn f() {}\n").unwrap();
    assert_eq!(seen(&main, None), one);
    assert!(!fp.exists(), "the same files in another worktree are built again");
    // The same worktree keeps its build.
    plant();
    assert_eq!(seen(&main, None), one);
    assert!(fp.exists(), "the worktree that built it keeps it");
    // A Cargo build outside loom holds the profile: loom can't hand the folder over, so the Cargo call does not run.
    std::fs::write(wt.join("lib.rs"), "pub fn g() {}\n").unwrap();
    std::fs::write(std::path::Path::new(folder).join("debug/.cargo-lock"), "").unwrap();
    let outside = std::fs::File::options()
        .read(true)
        .write(true)
        .open(std::path::Path::new(folder).join("debug/.cargo-lock"))
        .unwrap();
    outside.lock().unwrap();
    let _ = std::fs::remove_file(wt.join("seen"));
    let env = [("LOOM_HOST_FACTS", ok.as_str()), ("PATH", path.as_str())];
    let out = b
        .cmd(&["lock", "run", "heavy", "--local", "--fresh", "--", "cargo", "test"], &env)
        .current_dir(&wt)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "{err}");
    assert!(err.contains("a Cargo build outside loom holds"), "{err}");
    assert!(!wt.join("seen").exists() && fp.exists(), "nothing ran, nothing was dropped");
    drop(outside);
    assert_eq!(seen(&wt, Some("own")), format!("{} unset", wt.join("own").display()), "a given folder, absolute");
}

/// Two worktrees at one commit share a folder, but a workspace build carries its worktree's path
/// (`CARGO_MANIFEST_DIR`) and reads its ignored files: each worktree's tests run its own build, even when its files are
/// older than the other's build. A real Cargo build of a small crate.
#[cfg(unix)]
#[test]
fn twin_worktrees_each_run_their_own_build() {
    let b = Bin::new("shared-twins", 3);
    let ok = b.facts(60.0);
    let main = git_repo(&b, "twins");
    let put = |dir: &std::path::Path, path: &str, text: &str| {
        let f = dir.join(path);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    };
    put(&main, "Cargo.toml", "[package]\nname = \"twins\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
    put(&main, ".gitignore", "local.cfg\ntarget\n");
    put(
        &main,
        "build.rs",
        "fn main() {\n    println!(\"cargo:rerun-if-changed=local.cfg\");\n    \
         let cfg = std::fs::read_to_string(\"local.cfg\").unwrap_or_default();\n    \
         println!(\"cargo:rustc-env=LOCAL_CFG={}\", cfg.trim());\n}\n",
    );
    put(&main, "src/lib.rs", "pub const BUILT_FROM: &str = env!(\"CARGO_MANIFEST_DIR\");\n");
    put(
        &main,
        "tests/where.rs",
        "#[test]\nfn built_here() {\n    \
         let here = std::fs::canonicalize(std::env::current_dir().unwrap()).unwrap();\n    \
         assert_eq!(here, std::fs::canonicalize(twins::BUILT_FROM).unwrap());\n    \
         assert_eq!(std::fs::read_to_string(\"local.cfg\").unwrap().trim(), env!(\"LOCAL_CFG\"));\n}\n",
    );
    let git = |dir: &std::path::Path, args: &[&str]| {
        assert!(Command::new("git").args(args).current_dir(dir).status().unwrap().success(), "git {args:?}");
    };
    git(&main, &["add", "."]);
    git(&main, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "init"]);
    let (a, wt_b) = (b.dir.join("twin-a"), b.dir.join("twin-b"));
    for wt in [&a, &wt_b] {
        git(&main, &["worktree", "add", "-q", "--detach", &wt.display().to_string()]);
    }
    put(&a, "local.cfg", "alpha");
    put(&wt_b, "local.cfg", "beta");
    // B's files are older than A's build, as a checkout made earlier would be.
    let old = Command::new("find")
        .arg(&wt_b)
        .args(["-type", "f", "-exec", "touch", "-t", "202512010000", "{}", "+"])
        .status();
    assert!(old.unwrap().success());
    let (a_dir, b_dir) = (a.display().to_string(), wt_b.display().to_string());
    let env = [("LOOM_HOST_FACTS", ok.as_str()), ("A", a_dir.as_str()), ("B", b_dir.as_str())];
    let run = |wt: &std::path::Path, what: &str, command: &[&str]| {
        let mut args = vec!["lock", "run", "heavy", "--local", "--fresh", "--"];
        args.extend(command);
        let out = b.cmd(&args, &env).current_dir(wt).output().unwrap();
        let (o, e) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert_eq!(out.status.code(), Some(0), "{what} runs its own build:\n{o}\n{e}");
    };
    run(&a, "A", &["cargo", "test", "-q"]);
    run(&wt_b, "B", &["cargo", "test", "-q"]);
    // Both worktrees in one command, named only through variables.
    run(&a, "each of A and B", &["sh", "-c", "cd \"$A\" && cargo test -q && cd \"$B\" && cargo test -q"]);
    // A user's alias on a short name Cargo also uses builds a profile its words don't show.
    for wt in [&a, &wt_b] {
        put(wt, ".cargo/config.toml", "[alias]\nt = \"test --release\"\n");
    }
    run(&a, "A's alias", &["cargo", "t", "-q"]);
    run(&wt_b, "B's alias", &["cargo", "t", "-q"]);
    // Cargo by its full path passes the shim: what it builds is from sources loom can't name, so the next call in
    // the folder builds the workspace again.
    let which = Command::new("sh").args(["-c", "command -v cargo"]).output().unwrap();
    let real = String::from_utf8_lossy(&which.stdout).trim().to_string();
    put(&a, "src/lib.rs", "pub const BUILT_FROM: &str = env!(\"CARGO_MANIFEST_DIR\");\n// touched\n");
    let out = b
        .cmd(&["lock", "run", "heavy", "--local", "--fresh", "--", &real, "build", "-q"], &env)
        .current_dir(&a)
        .output();
    assert!(out.unwrap().status.success());
    let folders = std::fs::read_dir(b.dir.join("builds")).unwrap().flatten().map(|e| e.path());
    let folder = folders.into_iter().find(|p| p.join(".loom-target").exists()).unwrap();
    assert!(!folder.join(".loom-last-source").exists(), "the folder's sources are forgotten");
    run(&wt_b, "B after a build past the shim", &["cargo", "test", "-q"]);
}

/// A Cargo call for another worktree is refused while one of the same run still runs in the profile it needs, since
/// handing the profile over would replace the binaries the first is testing; once that call ends, the next one is
/// handed the folder. A command that only visits another repo builds one worktree and goes.
#[cfg(unix)]
#[test]
fn a_second_worktrees_cargo_call_waits_for_none_and_is_refused_while_the_first_runs() {
    let b = Bin::new("shared-two-calls", 3);
    let ok = b.facts(60.0);
    let main = git_repo(&b, "two-calls");
    let git = |args: &[&str]| assert!(Command::new("git").args(args).current_dir(&main).status().unwrap().success());
    std::fs::write(main.join("Cargo.toml"), "[package]\nname = \"two-calls\"\n").unwrap();
    std::fs::write(main.join(".gitignore"), "ran-*\ndone-*\nrelease\n").unwrap();
    git(&["add", "."]);
    git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "init"]);
    let other = b.dir.join("two-calls-b");
    git(&["worktree", "add", "-q", "--detach", &other.display().to_string()]);
    let elsewhere = git_repo(&b, "notes");
    // A first call holds on until the test releases it.
    let hold = "touch \"ran-$1\"; i=0; while [ -n \"$HOLD\" ] && [ ! -f \"$HOLD\" ] && [ $i -lt 600 ]; do \
                sleep 0.05; i=$((i+1)); done; touch \"done-$1\"";
    fake_tool(&b.dir.join("bin"), "cargo", hold);
    let path = format!("{}:/usr/bin:/bin", b.dir.join("bin").display());
    let (a, o, e) = (main.display().to_string(), other.display().to_string(), elsewhere.display().to_string());
    let env = [("LOOM_HOST_FACTS", ok.as_str()), ("PATH", path.as_str()), ("A", a.as_str()), ("B", o.as_str())];
    let run = |line: &str| {
        b.cmd(&["lock", "run", "heavy", "--local", "--", "sh", "-c", line], &env).current_dir(&main).output().unwrap()
    };
    let both = "(HOLD=\"$A/release\" cargo build &); i=0; \
                until [ -f \"$A/ran-build\" ] || [ $i -ge 600 ]; do sleep 0.05; i=$((i+1)); done; \
                cargo check; echo \"same=$?\"; test -f \"$A/done-build\" && echo first-ended; \
                cd \"$B\" && cargo test; echo \"second=$?\"; touch \"$A/release\"";
    let out = run(both);
    let (so, se) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(so.contains("same=0") && !so.contains("first-ended"), "the same worktree goes beside it: {so}\n{se}");
    assert!(so.contains("second=3"), "{so}\n{se}");
    let refused = se.contains("a Cargo call of this run still builds");
    assert!(refused && se.contains("one worktree's Cargo calls at a time"), "{se}");
    assert!(!other.join("ran-test").exists(), "the second call did not run");
    let after = run("cd \"$A\" && cargo build && cd \"$B\" && cargo test");
    assert_eq!(after.status.code(), Some(0), "one after the other: {}", String::from_utf8_lossy(&after.stderr));
    assert!(other.join("ran-test").exists());
    let visit = run(&format!("cargo build; cd {e} && git status --short"));
    assert_eq!(visit.status.code(), Some(0), "{}", String::from_utf8_lossy(&visit.stderr));
}

/// A heavy run nested in a run's command finds the run's hold even when a program between them closed the inherited
/// descriptor (Python's `subprocess` does): the holder is its ancestor.
#[cfg(unix)]
#[test]
fn a_nested_run_whose_descriptor_was_closed_still_runs_inside_its_holder() {
    let b = Bin::new("shared-nested-closed", 3);
    let ok = b.facts(60.0);
    let main = git_repo(&b, "nested-closed");
    let git = |args: &[&str]| assert!(Command::new("git").args(args).current_dir(&main).status().unwrap().success());
    git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
    let loom = env!("CARGO_BIN_EXE_loom");
    let line = format!(
        "fd=${{LOOM_TARGET_HELD%% *}}; eval \"exec $fd>&-\"; {loom} lock run heavy --wait 5s -- true; echo inner=$?"
    );
    let env = [("LOOM_HOST_FACTS", ok.as_str())];
    let out =
        b.cmd(&["lock", "run", "heavy", "--local", "--", "sh", "-c", &line], &env).current_dir(&main).output().unwrap();
    let (so, se) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(so.contains("inner=0"), "{so}\n{se}");
    assert!(se.contains("runs inside the heavy run that holds"), "{se}");
}
