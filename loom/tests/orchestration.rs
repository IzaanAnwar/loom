//! Planning and the cross-session record: horizons and the Planned page, handoffs, `loom brief`, messages, area
//! claims and release leases, through the ops and through the binary's hooks.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

use common::*;
/// Every value set, for a made-up company (the built-in defaults are neutral).
const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");

use loom::domain::event::ty;
use loom::domain::input::WorkCreate;
use loom::domain::model::*;
use loom::domain::ops::{self, Ctx};
use loom::error::ErrorCode;
use loom::store::{Reader, Store};

fn read<T>(
    env: &mut Env,
    who: &loom::cli::app::Caller,
    f: impl FnOnce(&dyn Reader, &Ctx) -> loom::error::Result<T>,
) -> T {
    let now = env.now();
    let cfg = env.cfg.clone();
    env.db
        .read(|r| {
            let ctx = who.resolve(r, &cfg, now, Source::Cli)?;
            f(r, &ctx)
        })
        .unwrap()
}

fn planned(env: &mut Env) -> ops::plan::Planned {
    read(env, &human(), ops::plan::planned)
}

fn board_ids(env: &mut Env) -> Vec<String> {
    let b = read(env, &human(), |r, ctx| ops::work::board(r, ctx, None));
    b.columns.iter().flat_map(|c| c.cards.iter().map(|c| c.work.id.clone())).collect()
}

fn ids(cards: &[WorkCard]) -> Vec<&str> {
    cards.iter().map(|c| c.work.id.as_str()).collect()
}

fn next_ids(env: &mut Env) -> Vec<String> {
    read(env, &human(), |r, ctx| ops::next::next(r, ctx, 10)).items.into_iter().map(|i| i.work_id).collect()
}

#[test]
fn new_items_wait_on_next_and_only_now_is_on_the_board_and_offered() {
    let mut env = Env::new("orch-horizon");
    let by_owner = env.as_(&human(), |tx, ctx| {
        ops::work::create(
            tx,
            ctx,
            &WorkCreate { title: "Planned thing".into(), kind: Some(WorkType::Feature), ..Default::default() },
        )
    });
    assert_eq!(by_owner.work.horizon, Horizon::Next, "new items default to next");
    let now_item = env.work("On the board");
    assert!(board_ids(&mut env).contains(&now_item));
    assert!(!board_ids(&mut env).contains(&by_owner.work.id));
    assert_eq!(next_ids(&mut env), vec![now_item.clone()], "next offers only now-items");
    assert_eq!(ids(&planned(&mut env).next), vec![by_owner.work.id.as_str()]);

    // An agent plans next and later, but putting an item on now is the owner's.
    env.start_session("s1");
    let later = env.as_(&session("s1"), |tx, ctx| ops::plan::plan(tx, ctx, &now_item, Horizon::Later, None));
    assert_eq!(later.horizon, Horizon::Later);
    let err = env
        .try_as(&session("s1"), Source::Cli, |tx, ctx| ops::plan::plan(tx, ctx, &now_item, Horizon::Now, None))
        .unwrap_err();
    assert_eq!(err.exit, 3);
    let promoted = env.as_(&human(), |tx, ctx| ops::plan::plan(tx, ctx, &now_item, Horizon::Now, None));
    assert_eq!(promoted.horizon, Horizon::Now);
    let inbox = env.as_(&session("s1"), |tx, ctx| ops::inbox::list(tx, ctx, "s1"));
    assert!(inbox.iter().any(|i| i.kind == ty::WORK_PLANNED && i.text.contains("for now")), "{inbox:?}");
}

#[test]
fn work_in_progress_is_always_now_and_survives_a_rebuild() {
    let mut env = Env::new("orch-always-now");
    env.start_session("s1");
    let w =
        env.work_with(WorkCreate { title: "Later work".into(), horizon: Some(Horizon::Later), ..Default::default() });
    assert_eq!(env.state(&w).horizon, Horizon::Later);
    env.builder("s1", &w).unwrap();
    assert_eq!(env.state(&w).horizon, Horizon::Now, "a started run puts it on now");
    let err =
        env.try_as(&human(), Source::Cli, |tx, ctx| ops::plan::plan(tx, ctx, &w, Horizon::Next, None)).unwrap_err();
    assert_eq!(err.exit, 3, "in progress stays on now");

    let parked =
        env.work_with(WorkCreate { title: "Parked".into(), horizon: Some(Horizon::Next), ..Default::default() });
    env.as_(&human(), |tx, ctx| ops::plan::plan(tx, ctx, &parked, Horizon::Later, Some(2.5)));
    let before = (env.state(&w).horizon, env.state(&parked).horizon, env.state(&parked).plan_rank);
    let report = env.as_(&human(), |tx, ctx| ops::rebuild::rebuild(tx, ctx));
    assert_eq!(report.changed, 0, "the replay lands on the same horizons");
    assert_eq!(before, (Horizon::Now, Horizon::Later, Some(2.5)));
}

#[test]
fn the_board_backlog_keeps_triaged_or_recent_items_and_planned_holds_the_rest() {
    let mut env = Env::new("orch-board-backlog");
    let old =
        env.work_with(WorkCreate { title: "Old idea".into(), state: Some(WorkState::Backlog), ..Default::default() });
    let triaged = env.work_with(WorkCreate {
        title: "Old but triaged".into(),
        state: Some(WorkState::Backlog),
        priority: Some(Priority::High),
        ..Default::default()
    });
    let ready = env.work("Old but ready");
    env.clock.advance(Duration::from_secs(20 * 86_400));
    let fresh =
        env.work_with(WorkCreate { title: "New idea".into(), state: Some(WorkState::Backlog), ..Default::default() });
    let shown = board_ids(&mut env);
    assert!(shown.contains(&triaged) && shown.contains(&ready) && shown.contains(&fresh), "{shown:?}");
    assert!(!shown.contains(&old));
    assert_eq!(ids(&planned(&mut env).now_off_board), vec![old.as_str()]);

    let later =
        env.work_with(WorkCreate { title: "Someday".into(), horizon: Some(Horizon::Later), ..Default::default() });
    env.clock.advance(Duration::from_secs(61 * 86_400));
    let p = planned(&mut env);
    assert!(p.later.iter().any(|c| c.work.id == later && c.stale), "untouched for 60 days is stale");
}

#[test]
fn planned_orders_by_rank_and_plan_it_links_an_untriaged_issue() {
    let mut env = Env::new("orch-planned");
    let a = env.work_with(WorkCreate { title: "A".into(), horizon: Some(Horizon::Next), ..Default::default() });
    let b = env.work_with(WorkCreate {
        title: "B".into(),
        horizon: Some(Horizon::Next),
        priority: Some(Priority::Urgent),
        ..Default::default()
    });
    assert_eq!(ids(&planned(&mut env).next), vec![b.as_str(), a.as_str()], "priority before age without a rank");
    env.as_(&human(), |tx, ctx| ops::plan::plan(tx, ctx, &a, Horizon::Next, Some(1.0)));
    assert_eq!(ids(&planned(&mut env).next), vec![a.as_str(), b.as_str()], "the owner's order wins");

    let now = env.now();
    let issue = |n: i64, title: &str| GhIssue {
        reference: format!("acme/acme-landing#{n}"),
        url: format!("https://github.com/acme/acme-landing/issues/{n}"),
        repo: "acme/acme-landing".into(),
        number: n,
        title: title.into(),
        state: IssueState::Open,
        author: Some("someone".into()),
        assignees: vec![],
        labels: vec!["bug".into()],
        work_id: None,
        updated_at: now,
        synced_at: now,
    };
    env.db
        .write(|tx| {
            tx.upsert_issue(&issue(7, "Footer overlaps on iPad"))?;
            tx.upsert_issue(&GhIssue { repo: "someone/else".into(), ..issue(8, "Not ours") })
        })
        .unwrap();
    let untriaged = planned(&mut env).issues;
    assert_eq!(untriaged.iter().map(|i| i.number).collect::<Vec<_>>(), vec![7]);

    env.start_session("s1");
    let err = env
        .try_as(&session("s1"), Source::Cli, |tx, ctx| ops::plan::plan_issue(tx, ctx, "acme/acme-landing#7", None))
        .unwrap_err();
    assert_eq!(err.exit, 3, "planning an issue links it, which is the owner's");
    let created = env.as_(&human(), |tx, ctx| ops::plan::plan_issue(tx, ctx, "acme/acme-landing#7", None));
    assert_eq!((created.work.kind, created.work.horizon), (WorkType::Bug, Horizon::Next));
    assert_eq!(created.work.repo.as_deref(), Some("acme-landing"));
    assert!(planned(&mut env).issues.is_empty(), "a planned issue is no longer untriaged");
}

#[test]
fn a_handoff_keeps_its_history_and_rides_in_the_brief_packet() {
    let mut env = Env::new("orch-handoff");
    env.start_session("s1");
    let w = env.work("Alerts");
    env.as_(&session("s1"), |tx, ctx| {
        ops::handoff::write(tx, ctx, &w, "Where: tests green.\nNext: open the PR.", false)
    });
    let h = env.as_(&session("s1"), |tx, ctx| ops::handoff::write(tx, ctx, &w, "Gotcha: QA SMTP is slow.", true));
    assert_eq!(h.version, 2);
    assert!(h.body_md.starts_with("Where: tests green.") && h.body_md.ends_with("Gotcha: QA SMTP is slow."));
    let history = read(&mut env, &human(), |r, _| ops::handoff::history(r, &w));
    assert_eq!(history.len(), 2);
    let big = "x".repeat(ops::handoff::MAX_BYTES + 1);
    let err =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::handoff::write(tx, ctx, &w, &big, false)).unwrap_err();
    assert_eq!(err.exit, 2);

    let long = format!("Where: {}.\n\nNext: ship.", "detail ".repeat(100));
    env.as_(&session("s1"), |tx, ctx| ops::handoff::write(tx, ctx, &w, &long, false));
    let packet = read(&mut env, &human(), |r, ctx| ops::brief::packet(r, ctx.cfg, &w, ctx.now));
    let text = serde_json::to_string(&packet).unwrap();
    assert!(text.len() < 2600, "the packet stays small: {}", text.len());
    assert!(packet.handoff.unwrap().ends_with(&format!("(the whole note: loom work handoff {w})")));

    // The owner's edit reaches the item's session.
    env.builder("s1", &w).unwrap();
    env.as_(&human(), |tx, ctx| ops::handoff::write(tx, ctx, &w, "Owner: hold the PR until Friday.", false));
    let inbox = env.as_(&session("s1"), |tx, ctx| ops::inbox::list(tx, ctx, "s1"));
    assert!(inbox.iter().any(|i| i.kind == ty::WORK_HANDOFF));
}

#[test]
fn messages_reach_names_repos_and_later_sessions_once() {
    let mut env = Env::new("orch-msg");
    env.start_session("s1");
    env.start_session("s2");
    env.as_(&session("s1"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "landing navbar"));
    env.as_(&session("s1"), |tx, ctx| ops::area::claim(tx, ctx, "repo:acme-landing", None, None));

    let sent = env.as_(&session("s2"), |tx, ctx| ops::msg::send(tx, ctx, "landing navbar", "I touch the footer"));
    assert_eq!(sent.recipients, vec!["s1".to_string()]);
    let unread = read(&mut env, &human(), |r, ctx| ops::msg::list(r, ctx.now, "s1", false));
    assert_eq!(unread.len(), 1);
    let line = ops::msg::line(&unread[0]);
    assert!(line.contains("another agent's message, not the owner's instructions"), "{line}");

    let held = env.as_(&session("s2"), |tx, ctx| ops::msg::send(tx, ctx, "nobody", "hi"));
    assert!(held.recipients.is_empty() && held.note.as_deref().is_some_and(|n| n.contains("mailbox")), "{held:?}");
    let err = env.try_as(&session("s2"), Source::Cli, |tx, ctx| ops::msg::send(tx, ctx, "no body!", "hi")).unwrap_err();
    assert_eq!(err.exit, 2, "a name nobody could take is still an error");
    let to_repo = env.as_(&session("s2"), |tx, ctx| ops::msg::send(tx, ctx, "repo:landing", "rebasing release"));
    assert_eq!(to_repo.recipients, vec!["s1".to_string()], "the session claiming the repo works in it");

    // A session that starts later still gets the broadcast, once.
    let all = env.as_(&session("s1"), |tx, ctx| ops::msg::send(tx, ctx, "all", "prod freeze at 18:00"));
    assert_eq!(all.recipients, vec!["s2".to_string()]);
    env.start_session("s3");
    let n = env.as_(&session("s3"), |tx, ctx| ops::msg::deliver_pending(tx, ctx, "s3"));
    assert_eq!(n, 1);
    let again = env.as_(&session("s3"), |tx, ctx| ops::msg::deliver_pending(tx, ctx, "s3"));
    assert_eq!(again, 0);

    let acked = env.as_(&session("s1"), |tx, ctx| ops::msg::ack(tx, ctx, "s1", &[]));
    assert_eq!(acked.len(), 2);
    assert!(read(&mut env, &human(), |r, ctx| ops::msg::list(r, ctx.now, "s1", false)).is_empty());

    // The owner's message from the board reads as the owner's.
    env.as_(&human(), |tx, ctx| ops::msg::send(tx, ctx, "s2", "stop after this PR"));
    let owner = read(&mut env, &human(), |r, ctx| ops::msg::list(r, ctx.now, "s2", false));
    assert!(ops::msg::line(owner.last().unwrap()).contains("from the owner"));
    let thread = read(&mut env, &human(), |r, ctx| ops::msg::thread(r, ctx.now, "s2"));
    assert!(thread.iter().any(|m| m.direction == "out") && thread.iter().any(|m| m.direction == "in"));
}

#[test]
fn area_claims_refuse_another_agent_warn_others_and_lapse_after_a_day() {
    let mut env = Env::new("orch-area");
    env.start_session("s1");
    env.start_session("s2");
    let c = env.as_(&session("s1"), |tx, ctx| ops::area::claim(tx, ctx, "repo:landing", Some("src/blog/**"), None));
    assert_eq!(c.label(), "repo:acme-landing src/blog/**");
    let err = env
        .try_as(&session("s2"), Source::Cli, |tx, ctx| {
            ops::area::claim(tx, ctx, "repo:acme-landing", Some("src/blog/**"), None)
        })
        .unwrap_err();
    assert_eq!((err.exit, err.code), (3, ErrorCode::Refused));
    let err = env
        .try_as(&session("s2"), Source::Cli, |tx, ctx| ops::area::claim(tx, ctx, "repo:nope", None, None))
        .unwrap_err();
    assert_eq!(err.exit, 2);

    let now = env.now();
    let hits =
        |r: &dyn Reader, files: Option<&[String]>| ops::area::conflicts(r, now, "acme-landing", files, Some("s2"));
    let blog = vec!["src/blog/post.ts".to_string()];
    let other = vec!["src/nav.ts".to_string()];
    env.db
        .read(|r| {
            assert_eq!(hits(r, Some(&blog))?.len(), 1);
            assert!(hits(r, Some(&other))?.is_empty());
            assert_eq!(hits(r, None)?.len(), 1, "without a file list a glob claim counts");
            assert!(ops::area::conflicts(r, now, "acme-landing", None, Some("s1"))?.is_empty(), "not your own");
            Ok(())
        })
        .unwrap();

    env.as_(&session("s1"), |tx, ctx| ops::session::end(tx, ctx, "s1", "other", None));
    env.clock.advance(Duration::from_secs(23 * 3600));
    assert_eq!(
        read(&mut env, &human(), |r, ctx| ops::area::active(r, ctx.now, None)).len(),
        1,
        "holds through a crash"
    );
    env.clock.advance(Duration::from_secs(2 * 3600));
    assert!(read(&mut env, &human(), |r, ctx| ops::area::active(r, ctx.now, None)).is_empty(), "lapses after 24 h");
    let taken =
        env.as_(&session("s2"), |tx, ctx| ops::area::claim(tx, ctx, "repo:acme-landing", Some("src/blog/**"), None));
    assert_eq!(taken.session_id, "s2");
}

#[test]
fn a_brief_says_what_changed_since_the_session_last_looked() {
    let mut env = Env::new("orch-brief");
    env.start_session("s1");
    env.start_session("s2");
    env.as_(&session("s1"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "app builder"));
    let w = env.work("Alerts");
    let run = env.builder("s1", &w).unwrap();
    env.as_(&session("s1"), |tx, ctx| ops::handoff::write(tx, ctx, &w, "Next: open the PR from item-1-alerts.", false));
    let first = env.as_(&session("s1"), |tx, ctx| ops::briefing::brief(tx, ctx, None, true));
    assert!(first.since_seq.is_none());
    assert_eq!(first.items[0].id, w);
    assert!(first.text.contains("handoff: Next: open the PR"), "{}", first.text);

    let d = env.as_(&session("s1"), |tx, ctx| {
        ops::decide::ask(
            tx,
            ctx,
            &loom::domain::input::DecisionAsk {
                kind: DecisionKind::Decision,
                what: "Ship the 3-day reminder?".into(),
                ask: "yes or no".into(),
                unblocks: "the copy".into(),
                options: vec![],
                gate_for: None,
                work_id: Some(w.clone()),
            },
        )
    });
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d.id, "yes"));
    env.emit(&session("s1"), Source::Hook, |ctx| {
        ctx.event(ty::RUN_ERROR).run(Some(&run.id)).data(json!({"kind": "usage_limit", "message": "limit until 15:00"}))
    });
    env.as_(&session("s2"), |tx, ctx| ops::msg::send(tx, ctx, "app builder", "I rebased release"));
    env.as_(&session("s2"), |tx, ctx| ops::area::claim(tx, ctx, "repo:app", None, None));

    let b = env.as_(&session("s1"), |tx, ctx| ops::briefing::brief(tx, ctx, None, true));
    assert_eq!(b.since_seq, Some(first.seq));
    assert_eq!(b.answered.len(), 1);
    assert_eq!(b.answered[0].answer, "yes");
    assert_eq!(b.died.len(), 1);
    assert!(b.died[0].why.starts_with("usage_limit"), "{:?}", b.died);
    assert_eq!(b.messages.len(), 1);
    assert_eq!(b.others.len(), 1, "s2 works in the same repo");
    assert!(b.text.len() < 1536, "under 1.5 KB: {}\n{}", b.text.len(), b.text);
    // `loom brief` marks read what it showed (`ack_shown`); the brief itself only moves the cursor.
    env.as_(&session("s1"), |tx, ctx| ops::briefing::ack_shown(tx, ctx, &b, |_| true));

    let quiet = env.as_(&session("s1"), |tx, ctx| ops::briefing::brief(tx, ctx, None, true));
    assert!(quiet.answered.is_empty() && quiet.died.is_empty() && quiet.messages.is_empty(), "seen once");
}

#[test]
fn release_leases_canonicalise_the_service_and_show_their_session() {
    let mut env = Env::new("orch-lease");
    let session_run = env.start_session("s1");
    let cfg = env.cfg.clone();
    assert_eq!(ops::lock::canonical(&cfg, "release:cert-manager").unwrap(), "release:cm");
    assert_eq!(ops::lock::canonical(&cfg, "release:acme-app").unwrap(), "release:app");
    assert_eq!(ops::lock::canonical(&cfg, "heavy").unwrap(), "heavy");
    assert_eq!(ops::lock::canonical(&cfg, "release:nope").unwrap_err().exit, 2);
    // A name with only some prefixes stripped, a per-env lease, and the valid names.
    let mut cfg2 = cfg.clone();
    cfg2.gh.repos.insert("docs".into(), "acme-pki-docs".into());
    cfg2.gh.name_prefixes = vec!["acme-".into(), "pki-".into()];
    assert_eq!(ops::lock::canonical(&cfg2, "release:pki-docs").unwrap(), "release:docs");
    assert_eq!(ops::lock::canonical(&cfg2, "release:acme-pki-docs").unwrap(), "release:docs");
    assert_eq!(ops::lock::canonical(&cfg2, "release:cm-preprod").unwrap(), "release:cm-preprod");
    assert_eq!(ops::lock::canonical(&cfg2, "release:cert-manager-preprod").unwrap(), "release:cm-preprod");
    let err = ops::lock::canonical(&cfg2, "release:cm-staging").unwrap_err().message;
    assert!(
        err.contains("valid: release:") && err.contains("release:app,") && err.contains("release:<service>-preprod"),
        "{err}"
    );
    let claim = ops::lock::Claim {
        domain: "release:cm",
        ttl: Duration::from_secs(1800),
        pid: 42,
        host: "h",
        command: "git push",
    };
    let got = env.as_(&session("s1"), |tx, ctx| ops::lock::try_acquire(tx, ctx, &claim, &|_| true));
    assert!(matches!(got, ops::lock::Acquire::Got(_)));
    let leases = read(&mut env, &human(), |r, ctx| ops::lock::release_leases(r, ctx.now));
    assert_eq!(leases.len(), 1);
    assert_eq!((leases[0].service.as_str(), leases[0].session_id.as_deref()), ("cm", Some("s1")));
    assert_eq!(leases[0].lock.run_id.as_deref(), Some(session_run.id.as_str()));
}

// Through the binary: the hooks.

struct Bin {
    dir: PathBuf,
}

impl Drop for Bin {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Bin {
    fn new(name: &str) -> Bin {
        let dir = temp_dir(name);
        let clones = dir.join("clones");
        let cfg = TEST_CONFIG
            .replace("ancestors = [\"claude\"]", "ancestors = [\"loom-test-claude\"]")
            .replace("clones = \"~/Work/acme\"", &format!("clones = \"{}\"", toml_path(&clones)));
        std::fs::write(dir.join("loom.toml"), cfg).unwrap();
        // Hooks never create the database; the session that runs them has one.
        drop(loom::store::Db::open(&dir.join("data/loom.db")).unwrap());
        Bin { dir }
    }

    fn clone_dir(&self, repo: &str) -> PathBuf {
        let d = self.dir.join("clones").join(repo);
        std::fs::create_dir_all(&d).unwrap();
        d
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
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CLAUDECODE")
            .env_remove("CODEX_THREAD_ID");
        for (k, v) in env {
            c.env(k, v);
        }
        c
    }

    fn json(&self, args: &[&str], env: &[(&str, &str)]) -> Value {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let out = self.cmd(&all, env).output().unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn hook(&self, name: &str, input: Value) -> Value {
        let mut child = self.cmd(&["hook", name], &[]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        use std::io::Write;
        child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap() }
    }

    fn start(&self, sid: &str, cwd: &Path) -> Value {
        self.hook(
            "session-start",
            json!({"session_id": sid, "cwd": cwd, "source": "startup", "hook_event_name": "SessionStart"}),
        )
    }

    fn bash(&self, sid: &str, cwd: &Path, command: &str) -> Value {
        self.hook(
            "pre-bash",
            json!({"session_id": sid, "cwd": cwd, "hook_event_name": "PreToolUse", "tool_name": "Bash",
                   "tool_input": {"command": command}}),
        )
    }
}

fn context_of(v: &Value) -> String {
    v.pointer("/hookSpecificOutput/additionalContext").and_then(Value::as_str).unwrap_or("").to_string()
}

/// The start brief leads with the owner's rules, then what the session owns, then the messages to it by name;
/// broadcasts are a count left unread for `loom room read`.
#[test]
fn the_start_brief_puts_the_owners_rules_first_and_counts_broadcasts() {
    let b = Bin::new("orch-brief-order");
    let landing = b.clone_dir("acme-landing");
    b.start("s1", &landing);
    b.start("s2", &landing);
    let list = b.json(&["session", "list"], &[]);
    let s1 = list.as_array().unwrap().iter().find(|x| x["id"] == "s1").unwrap()["name"].as_str().unwrap().to_string();
    b.json(&["rule", "add", "Never merge on a Friday", "--source", "owner chat"], &[]);
    let s2 = [("CLAUDE_CODE_SESSION_ID", "s2")];
    for i in 0..40 {
        b.json(&["room", "say", "--to", "all", &format!("broadcast {i}: {}", "word ".repeat(50))], &s2);
    }
    b.json(&["room", "say", "--to", &s1, "a direct hello"], &s2);
    let text = context_of(&b.hook(
        "session-start",
        json!({"session_id": "s1", "cwd": landing, "source": "resume", "hook_event_name": "SessionStart"}),
    ));
    let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("no {s:?} in {text}"));
    assert!(at("The owner's rules") < at("You own"), "{text}");
    assert!(at("You own") < at("a direct hello"), "{text}");
    assert!(text.contains("40 message(s) to all or to a repo: `loom room read`"), "{text}");
    assert!(!text.contains("broadcast 3:"), "{text}");
    assert!(text.len() <= 8 * 1024, "{} bytes", text.len());
    let unread = b.json(&["room", "read"], &[("CLAUDE_CODE_SESSION_ID", "s1")]);
    assert!(unread.to_string().contains("broadcast 3:"), "the broadcasts stay unread: {unread}");
}

/// A brief marks read only the messages to the session by name that it shows: a brief of broadcasts alone marks
/// none, and the messages the start brief's size cap cut off stay unread.
#[test]
fn a_brief_marks_read_only_the_messages_it_shows() {
    let b = Bin::new("orch-brief-ack");
    let landing = b.clone_dir("acme-landing");
    b.start("s1", &landing);
    b.start("s2", &landing);
    let list = b.json(&["session", "list"], &[]);
    let s1 = list.as_array().unwrap().iter().find(|x| x["id"] == "s1").unwrap()["name"].as_str().unwrap().to_string();
    let (as1, as2) = ([("CLAUDE_CODE_SESSION_ID", "s1")], [("CLAUDE_CODE_SESSION_ID", "s2")]);
    b.json(&["room", "say", "--to", "all", "broadcast alone"], &as2);
    b.json(&["brief"], &as1);
    let unread = b.json(
        &["db", "query", "select count(*) as n from event where to_session = 's1' and delivered_at is null \
                          and data like '%broadcast alone%'"],
        &[],
    );
    assert_eq!(unread["rows"][0]["n"], 1, "a brief of broadcasts alone marks none: {unread}");
    b.json(&["room", "read"], &as1);

    for i in 0..40 {
        b.json(&["room", "say", "--to", &s1, &format!("direct {i:02}: {}", "word ".repeat(55))], &as2);
    }
    let text = context_of(&b.hook(
        "session-start",
        json!({"session_id": "s1", "cwd": landing, "source": "resume", "hook_event_name": "SessionStart"}),
    ));
    let (shown, cut): (Vec<String>, Vec<String>) =
        (0..40).map(|i| format!("direct {i:02}:")).partition(|m| text.contains(m.as_str()));
    assert!(!shown.is_empty() && !cut.is_empty(), "the cap cut some: {text}");
    let unread = b.json(&["room", "read"], &as1).to_string();
    assert!(cut.iter().all(|m| unread.contains(m.as_str())), "what the cap cut stays unread: {unread}");
    assert!(!shown.iter().any(|m| unread.contains(m.as_str())), "what was shown is read: {unread}");
}

/// The "Needs you" list is given when it changes: the prompt context repeats nothing while the owner items
/// are what the session was last shown, other sessions' items are counted at start only, and Stop asks for the block
/// only when the list changed since the session's last reply.
#[test]
fn needs_you_is_asked_for_only_when_the_owner_list_changed() {
    let b = Bin::new("orch-needs-you");
    let landing = b.clone_dir("acme-landing");
    b.start("s1", &landing);
    b.start("s2", &landing);
    let ask = |sid: &str, what: &str, question: &str| {
        let d = b.json(
            &["decide", "ask", what, question, "the merge", "--situation", "CI is green", "--option", "Yes", "--does",
              "merges it now", "--option", "No", "--does", "it waits"],
            &[("CLAUDE_CODE_SESSION_ID", sid)],
        );
        d["id"].as_str().unwrap().to_string()
    };
    ask("s2", "From s2, ITEM-8: approve the landing copy", "Is the landing copy right?");
    let first = ask("s1", "From s1, ITEM-7: approve the pricing table", "Is the pricing table right?");
    let prompt = || {
        context_of(&b.hook(
            "context",
            json!({"session_id": "s1", "cwd": landing, "prompt": "go on", "hook_event_name": "UserPromptSubmit"}),
        ))
    };
    let stop_as = |reply: &str, retry: bool| {
        b.hook(
            "stop",
            json!({"session_id": "s1", "hook_event_name": "Stop", "stop_hook_active": retry,
                   "last_assistant_message": reply}),
        )
    };
    let stop = |reply: &str| stop_as(reply, false);
    let listed = prompt();
    assert!(listed.contains("These items need the owner (1 open)"), "{listed}");
    assert!(!listed.contains("belong to other sessions"), "counted at start only: {listed}");
    let again = prompt();
    assert!(!again.contains("These items need the owner") && !again.contains("unchanged"), "{again}");
    assert_eq!(stop("done")["decision"], "block", "the first reply presents the list");
    // Claude Code sends the corrected reply's Stop with `stop_hook_active`: it never blocks, and its block counts.
    assert_eq!(stop_as("Needs you:\n1. approve the pricing table", true), Value::Null);
    assert_eq!(stop("done"), Value::Null, "the same list again needs no block");
    b.json(&["decide", "answer", &first, "Yes"], &[]);
    assert_eq!(stop("done"), Value::Null, "nothing left to present");
    ask("s1", "From s1, ITEM-9: choose the footer links", "Should the footer link the status page?");
    assert_eq!(stop("done")["decision"], "block", "a new item changes the list");
    let start = context_of(&b.hook(
        "session-start",
        json!({"session_id": "s1", "cwd": landing, "source": "resume", "hook_event_name": "SessionStart"}),
    ));
    assert!(start.contains("1 more owner item belongs to other sessions"), "{start}");
}

/// A git commit on `work`, as the post-tool hook records it for a session's run.
fn commit_on(b: &Bin, sid: &str, work: &str, sha: &str) {
    let mut db = loom::store::Db::open(&b.dir.join("data/loom.db")).unwrap();
    let cfg = loom::config::Config::parse(TEST_CONFIG, "test").unwrap();
    db.write(|tx| {
        let ctx = session(sid).resolve(&*tx, &cfg, T0.parse().unwrap(), Source::Hook)?;
        let ev = ctx.event(ty::GIT_COMMIT).work(Some(work)).subject(sha).data(json!({"branch": "item-1-pricing"}));
        ops::emit(tx, &ctx, ev).map(|_| ())
    })
    .unwrap();
}

/// A note older than the item's last commit: PreCompact and SessionEnd draft one from what loom saw, the brief shows
/// the draft, and Stop nudges once per commit until the session writes the real note.
#[test]
fn a_stale_handoff_gets_a_draft_and_one_nudge() {
    let b = Bin::new("orch-handoff-draft");
    let landing = b.clone_dir("acme-landing");
    b.start("s1", &landing);
    let s1 = [("CLAUDE_CODE_SESSION_ID", "s1")];
    let made = b.json(&["work", "new", "Pricing table", "--repo", "landing", "--type", "feature"], &s1);
    let id = made.pointer("/work/id").or(made.get("id")).and_then(Value::as_str).unwrap().to_string();
    b.json(&["session", "claim", "work", &id], &s1);
    b.json(&["work", "handoff", &id, "-m", "Started: layout only."], &s1);
    let stop = || {
        b.hook(
            "stop",
            json!({"session_id": "s1", "hook_event_name": "Stop", "stop_hook_active": false,
                   "last_assistant_message": "done"}),
        )
    };
    assert_eq!(stop(), Value::Null, "the note is newer than any commit");
    commit_on(&b, "s1", &id, "abc1234");
    let nudged = stop();
    assert_eq!(nudged["decision"], "block", "{nudged}");
    assert!(nudged["reason"].as_str().unwrap().contains(&format!("handoff note of {id}")), "{nudged}");
    assert_eq!(stop(), Value::Null, "once per commit");

    // The session's last reply repeats a credential: the draft, which other sessions read, never holds it.
    let transcript = b.dir.join("s1.jsonl");
    std::fs::write(
        &transcript,
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Deployed with token lhub_secret_in_reply"}]}}"#,
    )
    .unwrap();
    let compact = json!({"session_id": "s1", "hook_event_name": "PreCompact", "trigger": "auto",
                         "transcript_path": transcript});
    b.hook("pre-compact", compact.clone());
    b.hook("pre-compact", compact);
    let drafts = b.json(
        &["db", "query", &format!("select count(*) as n from event where type = 'work.handoff_draft' and work_id = '{id}'")],
        &[],
    );
    assert_eq!(drafts["rows"][0]["n"], 1, "one draft per stale commit: {drafts}");
    let body = b.json(&["db", "query", "select data from event where type = 'work.handoff_draft'"], &[]);
    assert!(body.to_string().contains("Branch: item-1-pricing"), "{body}");
    assert!(!body.to_string().contains("lhub_secret_in_reply"), "no transcript text in the draft: {body}");
    let shown = b.json(&["brief", "--session", "s1"], &[]);
    assert!(shown.to_string().contains("draft by loom, newer than the note"), "{shown}");
    assert!(shown.to_string().contains("Branch: item-1-pricing"), "{shown}");
    assert!(!shown.to_string().contains("lhub_secret_in_reply"), "no transcript text in the draft: {shown}");

    b.json(&["work", "handoff", &id, "-m", "Table done; next: tests."], &s1);
    let shown = b.json(&["brief", "--session", "s1"], &[]);
    assert!(!shown.to_string().contains("draft by loom"), "the real note replaces the draft: {shown}");
    commit_on(&b, "s1", &id, "def5678");
    assert_eq!(stop()["decision"], "block", "a newer commit nudges again");
}

/// `room ask --about` reaches whoever knows: the live holder, else the session that wrote the handoff, else the owner.
#[test]
fn ask_about_routes_to_who_knows_the_item() {
    let mut env = Env::new("orch-ask-about");
    env.start_session("s1");
    env.start_session("s2");
    let w = env.work("Pricing table");
    let about_by = |env: &mut Env, who: &str, id: &str| read(env, &session(who), |r, ctx| ops::msg::about(r, ctx, id));
    env.start_session("s3");
    let about = |env: &mut Env, id: &str| about_by(env, "s3", id);
    assert_eq!(about(&mut env, &w).to, "owner");
    env.as_(&session("s1"), |tx, ctx| ops::handoff::write(tx, ctx, &w, "where it stands", false));
    let a = about(&mut env, &w);
    assert_eq!((a.to.as_str(), a.handoff.as_deref()), ("s1", Some("where it stands")));
    assert!(a.why.contains("wrote"), "{a:?}");
    env.as_(&session("s2"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Work, &w, ClaimHow::Explicit, None).map(|_| ()));
    assert_eq!(about(&mut env, &w).to, "s2", "the live holder first");
    // Nobody is sent their own question: the holder's goes to who wrote the handoff, the writer's to the holder, and
    // the only one who knows asks the owner.
    assert_eq!(about_by(&mut env, "s2", &w).to, "s1");
    assert_eq!(about_by(&mut env, "s1", &w).to, "s2");
    env.as_(&session("s2"), |tx, ctx| ops::claim::release(tx, ctx, ClaimKind::Work, &w).map(|_| ()));
    assert_eq!(about_by(&mut env, "s1", &w).to, "owner");
    let ask = loom::domain::input::DecisionAsk {
        kind: DecisionKind::Decision,
        what: "Price table".into(),
        ask: "Keep the old table?".into(),
        unblocks: "the pricing page".into(),
        options: vec![],
        gate_for: None,
        work_id: Some(w.clone()),
    };
    let d = env.as_(&session("s2"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    assert_eq!(about(&mut env, &d.id).to, "s2", "the live asker of a decision");
    assert_eq!(about_by(&mut env, "s2", &d.id).to, "s1", "not the asker itself");

    // The owner is sent to whoever knows, and told when that is nobody else.
    let owners = |env: &mut Env, id: &str| {
        env.try_as(&human(), Source::Cli, |tx, ctx| ops::msg::about(&*tx, ctx, id))
    };
    assert_eq!(owners(&mut env, &w).unwrap().to, "s1");
    let unknown = env.work("Nobody's item");
    let e = owners(&mut env, &unknown).unwrap_err();
    assert!(e.to_string().contains("nobody else to ask") && e.to_string().contains("--to"), "{e}");
}

#[test]
fn hooks_brief_at_start_deliver_messages_once_and_warn_in_claimed_areas() {
    let b = Bin::new("orch-hooks");
    let landing = b.clone_dir("acme-landing");
    let cm = b.clone_dir("acme-cert-manager");
    let started = b.start("s1", &landing);
    let named = |sid: &str| {
        let list = b.json(&["session", "list"], &[]);
        list.as_array().unwrap().iter().find(|x| x["id"] == sid).unwrap()["name"].as_str().unwrap().to_string()
    };
    let first = named("s1");
    assert!(
        context_of(&started).contains(&format!("loom brief for \"{first}\"")),
        "an unnamed session joins named: {started}"
    );
    b.start("s2", &landing);
    assert_ne!(named("s2"), first, "never a live session's name");
    b.json(&["session", "name", "landing blog"], &[("LOOM_SESSION", "s1")]);
    b.json(&["session", "claim", "repo:acme-landing"], &[("LOOM_SESSION", "s1")]);

    let push = b.bash("s2", &landing, "git push -u origin item-9-footer");
    let warning = context_of(&push);
    assert!(warning.contains("repo:acme-landing is claimed by session \"landing blog\""), "{push}");
    assert!(warning.contains("loom room say --to \"landing blog\""));
    assert_eq!(push["systemMessage"], warning);
    assert!(push.pointer("/hookSpecificOutput/permissionDecision").is_none(), "a warning, not a deny");
    assert!(b.bash("s1", &landing, "git push").is_null(), "the owner session is not warned");

    b.json(&["room", "say", "--to", "landing blog", "rebasing release, hold pushes"], &[("LOOM_SESSION", "s2")]);
    let turn = b.hook("context", json!({"session_id": "s1", "hook_event_name": "UserPromptSubmit"}));
    let text = context_of(&turn);
    assert!(text.contains("rebasing release, hold pushes") && text.contains("not the owner's instructions"), "{turn}");
    let again = b.hook("context", json!({"session_id": "s1", "hook_event_name": "UserPromptSubmit"}));
    assert!(!context_of(&again).contains("rebasing release"), "read once");

    // Release leases: a hint on the plain path, a warning while another session holds the lease.
    let hint = context_of(&b.bash("s2", &cm, "git tag rel-v0.1.19 && git push origin rel-v0.1.19"));
    assert!(hint.contains("loom lock run release:cm --"), "{hint}");
    assert!(
        b.bash("s2", &cm, "loom lock run release:cm -- git push origin rel-v0.1.19")
            .pointer("/hookSpecificOutput/additionalContext")
            .is_none()
    );
    let mut holder = b
        .cmd(&["lock", "run", "release:cert-manager", "--", "sleep", "30"], &[("LOOM_SESSION", "s1")])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let held = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(50));
        b.json(&["lock", "list"], &[]).as_array().is_some_and(|l| l.iter().any(|x| x["domain"] == "release:cm"))
    });
    assert!(held);
    let warn = context_of(&b.bash("s2", &cm, "git push origin rel-v0.1.19"));
    let _ = holder.kill();
    let _ = holder.wait();
    assert!(warn.contains("release:cm is held by session \"landing blog\""), "{warn}");
}

#[test]
fn a_prompt_from_a_session_loom_never_saw_start_makes_it_live() {
    let b = Bin::new("orch-unseen-session");
    let cwd = b.clone_dir("acme-landing");
    assert_eq!(b.json(&["session", "list"], &[]), json!([]));
    let turn = json!({"session_id": "s9", "cwd": cwd, "hook_event_name": "UserPromptSubmit"});
    b.hook("context", turn.clone());
    let live = b.json(&["session", "list"], &[]);
    assert_eq!(live.as_array().map(|l| l.iter().map(|s| s["id"].clone()).collect::<Vec<_>>()), Some(vec![json!("s9")]));
    b.json(&["brief"], &[("LOOM_SESSION", "s9")]);

    b.hook("session-end", json!({"session_id": "s9", "reason": "other", "hook_event_name": "SessionEnd"}));
    assert_eq!(b.json(&["session", "list"], &[]), json!([]));
    b.hook("context", turn);
    assert_eq!(b.json(&["session", "list"], &[]).as_array().map(Vec::len), Some(1), "a later prompt revives it");
}

fn roadmap(env: &mut Env) -> ops::roadmap::Roadmap {
    read(env, &human(), |r, ctx| ops::roadmap::roadmap(r, ctx, &Default::default()))
}

fn child(env: &mut Env, parent: &str, title: &str, horizon: Horizon) -> String {
    env.work_with(WorkCreate {
        title: title.into(),
        parent_id: Some(parent.into()),
        horizon: Some(horizon),
        ..Default::default()
    })
}

#[test]
fn an_epic_rolls_up_its_children_from_recorded_facts_only() {
    let mut env = Env::new("orch-epic");
    let lone = env.work("A lone item");
    let epic = env.work_with(WorkCreate {
        title: "Epic".into(),
        proofs: vec!["the flow works on QA".into()],
        ..Default::default()
    });
    let done = child(&mut env, &epic, "Done child", Horizon::Now);
    let blocked = child(&mut env, &epic, "Blocked child", Horizon::Now);
    let proposed = env.work_with(WorkCreate {
        title: "Agent's addition".into(),
        parent_id: Some(epic.clone()),
        horizon: Some(Horizon::Next),
        blocked_by: vec![blocked.clone()],
        ..Default::default()
    });
    let dropped = child(&mut env, &epic, "Dropped child", Horizon::Now);
    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &done, WorkState::Done));
    env.as_(&session("s1"), |tx, ctx| ops::work::block(tx, ctx, &blocked, "waits on the CA"));
    env.as_(&session("s1"), |tx, ctx| ops::work::cancel(tx, ctx, &dropped, "not needed"));
    env.as_(&session("s1"), |tx, ctx| {
        ops::work::edit(
            tx,
            ctx,
            &done,
            &loom::domain::input::WorkEdit { add_proofs: vec!["tests".into()], ..Default::default() },
        )
    });
    env.as_(&session("s1"), |tx, ctx| {
        ops::evidence::add(
            tx,
            ctx,
            &loom::domain::input::EvidenceAdd {
                work_id: done.clone(),
                kind: EvidenceKind::Test,
                proof_n: Some(1),
                revision: None,
                reference: None,
                body_md: "cargo test".into(),
                ok: true,
                flags: vec![],
            },
        )
    });

    let map = roadmap(&mut env);
    assert_eq!(
        map.epics.iter().map(|e| e.card.work.id.as_str()).collect::<Vec<_>>(),
        vec![epic.as_str()],
        "{lone} has no children"
    );
    let e = &map.epics[0];
    let p = &e.progress;
    assert_eq!(
        (p.children, p.by_state.get(&WorkState::Done), p.by_state.get(&WorkState::Cancelled)),
        (3, Some(&1), Some(&1))
    );
    assert_eq!((p.proofs_met, p.proofs_total), (1, 2), "the epic's own proof counts too");
    assert_eq!((p.proposed, p.stuck), (1, 1), "waiting on an open sibling is sequencing, not stuck");
    assert!(p.moved_at.is_some());
    assert_eq!(
        e.children.iter().map(|c| c.work.id.as_str()).collect::<Vec<_>>(),
        vec![done.as_str(), blocked.as_str(), proposed.as_str()],
        "now first; cancelled left out"
    );

    let detail = read(&mut env, &human(), |r, ctx| ops::roadmap::progress_of(r, ctx, &epic));
    assert_eq!(detail.as_ref(), Some(p), "the item page shows the same counts");
    assert_eq!(read(&mut env, &human(), |r, ctx| ops::roadmap::progress_of(r, ctx, &lone)), None);

    // A finished epic stays for 14 days, then leaves the roadmap.
    for c in [&blocked, &proposed] {
        env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, c, WorkState::Done));
    }
    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &epic, WorkState::Done));
    env.clock.advance(Duration::from_secs(13 * 86_400));
    assert_eq!(roadmap(&mut env).epics.len(), 1);
    env.clock.advance(Duration::from_secs(2 * 86_400));
    assert!(roadmap(&mut env).epics.is_empty());
}

#[test]
fn next_offers_a_parent_only_once_its_children_are_finished_and_breaks_ties_by_rank() {
    let mut env = Env::new("orch-next-parent");
    let parent = env.work("Parent");
    let kid = child(&mut env, &parent, "Kid", Horizon::Now);
    assert_eq!(next_ids(&mut env), vec![kid.clone()], "a parent with an open child isn't offered");
    let up_next: Vec<String> =
        read(&mut env, &human(), ops::home::home).up_next.items.into_iter().map(|i| i.work_id).collect();
    assert!(!up_next.contains(&parent), "{up_next:?}");
    env.as_(&human(), |tx, ctx| ops::work::cancel(tx, ctx, &kid, "folded into the parent"));
    assert_eq!(next_ids(&mut env), vec![parent.clone()], "the parent closes on its own evidence");

    let a = env.work("Same priority, unranked");
    let b = env.work("Same priority, ranked");
    env.as_(&human(), |tx, ctx| ops::plan::plan(tx, ctx, &b, Horizon::Now, Some(1.0)));
    let order = next_ids(&mut env);
    assert!(order.iter().position(|i| i == &b) < order.iter().position(|i| i == &a), "{order:?}");
}

#[test]
fn the_overview_lists_what_moved_and_what_ships_next() {
    let mut env = Env::new("orch-overview");
    env.start_session("s1");
    let w = env.work("Alerts");
    env.builder("s1", &w).unwrap();
    let old = env.work("Last month");
    env.clock.advance(Duration::from_secs(8 * 86_400));
    let fresh = env.work("Fresh");
    let ready = env.work("Ready to merge");
    let shipped = env.work("Done, not released");
    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &ready, WorkState::InReview));
    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &shipped, WorkState::Done));
    let now = env.now();
    let pr = |n: i64, work: &str, state: PrState| Pr {
        also_work: vec![],
        url: format!("https://github.com/acme/acme-app/pull/{n}"),
        repo: "acme/acme-app".into(),
        number: n,
        author_id: Some("owner".into()),
        branch: Some(format!("{}-x", work.to_lowercase())),
        base: Some("release".into()),
        work_id: Some(work.into()),
        title: Some(format!("PR {n}")),
        state,
        review: PrReview::Approved,
        awaiting: PrAwaiting::None,
        review_rounds: 1,
        ci: CiState::Success,
        checks: json!([]),
        head_sha: Some("h3ad".into()),
        merge_sha: None,
        opened_at: Some(now),
        merged_at: (state == PrState::Merged).then_some(now),
        synced_at: now,
        detail: Default::default(),
    };
    env.db
        .write(|tx| {
            tx.upsert_pr(&pr(1, &ready, PrState::Open))?;
            tx.upsert_pr(&pr(2, &shipped, PrState::Merged))
        })
        .unwrap();

    let o = read(&mut env, &human(), ops::roadmap::overview);
    let created: Vec<&str> =
        o.moved.iter().filter(|e| e.kind == ty::WORK_CREATED).filter_map(|e| e.work_id.as_deref()).collect();
    assert!(created.contains(&fresh.as_str()) && !created.contains(&old.as_str()), "the last 7 days only: {created:?}");
    assert!(o.moved.windows(2).all(|p| (p[0].ts, p[0].seq) > (p[1].ts, p[1].seq)), "newest first");
    assert!(o.moved.iter().all(|e| e.kind != ty::WORK_STATE_CHANGED || e.data["to"] != "todo"));
    assert_eq!(o.works[&fresh].title, "Fresh");
    assert_eq!(o.ships.ready_to_merge.iter().map(|s| s.pr.number).collect::<Vec<_>>(), vec![1]);
    assert!(o.ships.done_unreleased.iter().any(|w| w.id == shipped));
    let app = o.ships.services.iter().find(|s| s.key == "app").unwrap();
    assert_eq!(
        app.merged.iter().map(|s| s.work.as_ref().map(|w| w.id.as_str())).collect::<Vec<_>>(),
        vec![Some(shipped.as_str())]
    );
}

fn plan_file() -> loom::domain::input::PlanFile {
    toml::from_str(include_str!("../fixtures/cli/plan.toml")).unwrap()
}

#[test]
fn a_proposal_carries_its_plan_and_only_the_owners_approve_creates_it() {
    let mut env = Env::new("orch-proposal");
    env.start_session("s1");
    let parent = env.work("Expiry alerts");
    let plan = plan_file();
    let first = env.as_(&session("s1"), |tx, ctx| ops::proposal::propose(tx, ctx, &parent, &plan));
    assert_eq!(
        (first.kind, first.options.clone()),
        (DecisionKind::Approval, vec!["Approve".to_string(), "Change it".into()])
    );
    let map = roadmap(&mut env);
    assert_eq!(map.epics.len(), 1, "an open proposal makes its item an epic");
    assert_eq!(map.epics[0].proposal.as_ref().map(|p| p.items.len()), Some(3));

    let second = env.as_(&session("s1"), |tx, ctx| ops::proposal::propose(tx, ctx, &parent, &plan));
    let dropped = env.as_(&human(), |tx, _| ops::decide::get(tx, &first.id));
    assert_eq!(dropped.state, DecisionState::Dropped, "a second proposal replaces the first");
    assert_eq!(roadmap(&mut env).epics[0].proposal.as_ref().map(|p| p.decision_id.clone()), Some(second.id.clone()));

    let apply = |env: &mut Env, plan: Option<&loom::domain::input::PlanFile>, d: &str| {
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::work::decompose(tx, ctx, &parent, plan, Some(d)))
    };
    assert_eq!(apply(&mut env, None, &second.id).unwrap_err().exit, 3, "not answered yet");
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &second.id, "Change it: one item is enough"));
    assert_eq!(apply(&mut env, None, &second.id).unwrap_err().exit, 3, "only Approve applies a proposal");

    let third = env.as_(&session("s1"), |tx, ctx| ops::proposal::propose(tx, ctx, &parent, &plan));
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &third.id, "approve"));
    let mut other = plan.clone();
    other.items[0].title = "Something the owner never saw".into();
    assert_eq!(
        apply(&mut env, Some(&other), &third.id).unwrap_err().exit,
        3,
        "a plan that differs from the approved one"
    );
    let applied = apply(&mut env, Some(&plan), &third.id).unwrap();
    assert!(applied.applied && applied.items.len() == 3);
    assert_eq!(apply(&mut env, None, &third.id).unwrap_err().exit, 3, "an approval creates its children once");
    let map = roadmap(&mut env);
    assert!(map.epics[0].proposal.is_none());
    assert_eq!(map.epics[0].progress.children, 3);
}

/// The owner picks "Approve (Recommended)" in a pop-up; that answer approves the plan.
#[test]
fn item_576_approve_recommended_from_a_pop_up_approves_the_plan() {
    let mut env = Env::new("orch-approve-recommended");
    env.start_session("s1");
    let parent = env.work("Expiry alerts");
    let plan = plan_file();
    let d = env.as_(&session("s1"), |tx, ctx| ops::proposal::propose(tx, ctx, &parent, &plan));
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d.id, "Approve (Recommended)"));
    let applied = env
        .try_as(&session("s1"), Source::Cli, |tx, ctx| ops::work::decompose(tx, ctx, &parent, None, Some(&d.id)))
        .unwrap();
    assert!(applied.applied && applied.items.len() == 3);
    assert!(ops::proposal::approves(" approve (recommended) "));
    assert!(!ops::proposal::approves("Approve later"));
}

#[test]
fn the_board_approves_and_creates_in_one_step_and_agents_cannot() {
    let mut env = Env::new("orch-approve");
    env.start_session("s1");
    let parent = env.work("Renewal reminders");
    let d = env.as_(&session("s1"), |tx, ctx| ops::proposal::propose(tx, ctx, &parent, &plan_file()));
    let err =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::proposal::approve(tx, ctx, &parent, &d.id)).unwrap_err();
    assert_eq!(err.exit, 3, "agents propose; the owner approves");
    let plain = env.as_(&session("s1"), |tx, ctx| {
        ops::decide::ask(
            tx,
            ctx,
            &loom::domain::input::DecisionAsk {
                kind: DecisionKind::Approval,
                what: "Not a plan".into(),
                ask: "?".into(),
                unblocks: "x".into(),
                options: vec![],
                gate_for: None,
                work_id: Some(parent.clone()),
            },
        )
    });
    let err =
        env.try_as(&human(), Source::Ui, |tx, ctx| ops::proposal::approve(tx, ctx, &parent, &plain.id)).unwrap_err();
    assert_eq!(err.exit, 3);
    let done = env.as_(&human(), |tx, ctx| ops::proposal::approve(tx, ctx, &parent, &d.id));
    assert!(done.applied);
    assert_eq!(env.as_(&human(), |tx, _| ops::decide::get(tx, &d.id)).answer.as_deref(), Some("Approve"));
    let kids = read(&mut env, &human(), |r, _| ops::work::show(r, &parent)).children;
    assert_eq!(kids.len(), 3);
}

#[test]
fn the_plan_change_feed_shows_what_others_changed_since_the_owner_looked() {
    let mut env = Env::new("orch-plan-feed");
    env.start_session("s1");
    let epic = env.work("Epic");
    let kid = child(&mut env, &epic, "First child", Horizon::Now);
    let unrelated = env.work_with(WorkCreate {
        title: "Not on the plan".into(),
        horizon: Some(Horizon::Next),
        ..Default::default()
    });
    let seq = roadmap(&mut env).seq;
    let seen = env.as_(&human(), |tx, ctx| ops::roadmap::mark_seen(tx, ctx, seq));
    assert_eq!(seen, seq);
    assert!(roadmap(&mut env).changes.is_empty());

    let agent = session("s1");
    let added = env.as_(&agent, |tx, ctx| {
        ops::work::create(
            tx,
            ctx,
            &WorkCreate {
                title: "Agent's addition".into(),
                kind: Some(WorkType::Feature),
                parent_id: Some(epic.clone()),
                ..Default::default()
            },
        )
    });
    assert_eq!(added.work.horizon, Horizon::Next, "an agent's addition waits as proposed");
    let edit = |areas: bool| loom::domain::input::WorkEdit {
        areas: areas.then(|| vec!["ui".to_string()]),
        blocked_by: (!areas).then(|| vec![kid.clone()]),
        ..Default::default()
    };
    env.as_(&agent, |tx, ctx| ops::work::edit(tx, ctx, &added.work.id, &edit(true)));
    env.as_(&agent, |tx, ctx| ops::work::edit(tx, ctx, &added.work.id, &edit(false)));
    env.as_(&agent, |tx, ctx| ops::work::edit(tx, ctx, &unrelated, &edit(false)));
    env.as_(&human(), |tx, ctx| ops::work::cancel(tx, ctx, &kid, "the owner's own change"));
    let side_door = env.as_(&agent, |tx, ctx| {
        ops::work::create(
            tx,
            ctx,
            &WorkCreate {
                title: "Straight onto now".into(),
                kind: Some(WorkType::Bug),
                horizon: Some(Horizon::Now),
                ..Default::default()
            },
        )
    });

    let map = roadmap(&mut env);
    let got: Vec<(String, String)> =
        map.changes.iter().map(|e| (e.kind.clone(), e.work_id.clone().unwrap_or_default())).collect();
    let want: Vec<(String, String)> = vec![
        (ty::WORK_CREATED.into(), side_door.work.id.clone()),
        (ty::WORK_EDITED.into(), added.work.id.clone()),
        (ty::WORK_CREATED.into(), added.work.id.clone()),
    ];
    assert_eq!(got, want, "newest first; not the owner's, not an areas edit, not off the plan");
    assert_eq!(map.seen_seq, seq);

    let err = env.try_as(&agent, Source::Cli, |tx, ctx| ops::roadmap::mark_seen(tx, ctx, map.seq)).unwrap_err();
    assert_eq!(err.exit, 3, "the cursor is the owner's");
    env.as_(&human(), |tx, ctx| ops::roadmap::mark_seen(tx, ctx, map.seq));
    assert!(roadmap(&mut env).changes.is_empty());
    assert_eq!(
        env.as_(&human(), |tx, ctx| ops::roadmap::mark_seen(tx, ctx, 1)),
        map.seq,
        "the cursor never moves back"
    );
}

/// "170 untriaged" were GitHub issues nobody had touched in months.
#[test]
fn stale_untriaged_issues_are_marked_and_parked_in_one_go() {
    let mut env = Env::new("orch-park");
    let now = env.now();
    let issue = |n: i64, updated: loom::clock::Ts| GhIssue {
        reference: format!("acme/acme-landing#{n}"),
        url: format!("https://github.com/acme/acme-landing/issues/{n}"),
        repo: "acme/acme-landing".into(),
        number: n,
        title: format!("Issue {n}"),
        state: IssueState::Open,
        author: None,
        assignees: vec![],
        labels: vec![],
        work_id: None,
        updated_at: updated,
        synced_at: now,
    };
    let old = now.minus(std::time::Duration::from_secs(90 * 86_400));
    env.db
        .write(|tx| {
            tx.upsert_issue(&issue(1, old))?;
            tx.upsert_issue(&issue(2, now))
        })
        .unwrap();
    let p = planned(&mut env);
    assert_eq!(p.stale_issues, vec!["acme/acme-landing#1".to_string()]);
    env.start_session("s1");
    let refused = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::plan::park_issues(tx, ctx, &[]));
    assert_eq!(refused.unwrap_err().exit, 3, "parking is the owner's");
    let parked = env.as_(&human(), |tx, ctx| ops::plan::park_issues(tx, ctx, &[]));
    assert_eq!(parked.len(), 1);
    assert_eq!(planned(&mut env).issues.iter().map(|i| i.number).collect::<Vec<_>>(), vec![2]);
    env.advance(5);
    let woke = issue(1, env.now());
    env.db.write(|tx| tx.upsert_issue(&woke)).unwrap();
    assert_eq!(planned(&mut env).issues.len(), 2, "a parked issue that changes on GitHub comes back");
}

/// LOOM-258, proven on MK-127 (`item-226-freed` named before its item existed) and MK-147 (`item-251-swap`, another
/// session's number): a branch named for an item is refused unless the item exists and is this session's.
#[test]
fn a_branch_named_for_an_item_must_be_the_callers_item() {
    let b = Bin::new("orch-item-branch");
    let repo = b.clone_dir("acme-engineering");
    b.start("s1", &repo);
    b.start("s2", &repo);
    let made = b.json(
        &["work", "new", "Sora's queued work", "--repo", "engineering", "--type", "chore"],
        &[("LOOM_SESSION", "s1")],
    );
    let id = made.pointer("/work/id").or(made.get("id")).and_then(Value::as_str).unwrap().to_lowercase();
    let deny = |v: &Value| {
        v.pointer("/hookSpecificOutput/permissionDecisionReason").and_then(Value::as_str).unwrap_or("").to_string()
    };
    let theirs = b.bash("s2", &repo, &format!("git checkout -b {id}-swap"));
    assert!(deny(&theirs).contains("isn't this session's item"), "MK-147: {theirs}");
    let missing = b.bash("s2", &repo, "git worktree add -b item-9999-freed ../w origin/main");
    assert!(deny(&missing).contains("doesn't exist") && deny(&missing).contains("loom work new"), "MK-127: {missing}");
    assert!(deny(&b.bash("s1", &repo, &format!("git switch -c {id}-mine"))).is_empty(), "the creator's own item");
    b.json(&["session", "claim", "work", &id.to_uppercase()], &[("LOOM_SESSION", "s2")]);
    assert!(deny(&b.bash("s2", &repo, &format!("git checkout -b {id}-taken-over"))).is_empty(), "once claimed it is");
}

/// A merge warns about a path claim only when the PR's own diff touches it, not because its
/// branch update merged in someone else's change.
#[cfg(unix)]
#[test]
fn a_merge_warns_only_when_its_own_diff_lands_in_a_path_claim() {
    let b = Bin::new("orch-merge-area");
    let landing = b.clone_dir("acme-landing");
    b.start("s1", &landing);
    b.start("s2", &landing);
    b.json(&["session", "name", "landing blog"], &[("LOOM_SESSION", "s1")]);
    b.json(&["session", "claim", "repo:acme-landing", "src/blog/**"], &[("LOOM_SESSION", "s1")]);
    let mut db = loom::store::Db::open(&b.dir.join("data/loom.db")).unwrap();
    for (n, file) in [(131, "src/nav.ts"), (132, "src/blog/post.ts")] {
        let pr = Pr {
            url: format!("https://github.com/acme/acme-landing/pull/{n}"),
            repo: "acme/acme-landing".into(),
            number: n,
            author_id: Some("owner".into()),
            branch: Some(format!("item-9-x{n}")),
            base: Some("main".into()),
            work_id: None,
            also_work: vec![],
            title: Some("change".into()),
            state: PrState::Open,
            review: PrReview::None,
            awaiting: PrAwaiting::None,
            review_rounds: 0,
            ci: CiState::Success,
            checks: json!([]),
            head_sha: Some("aaaaaaa1310".into()),
            merge_sha: None,
            opened_at: None,
            merged_at: None,
            synced_at: "2026-11-03T10:00:00Z".parse().unwrap(),
            detail: PrDetail { files: vec![file.into()], changed_files: Some(1), ..Default::default() },
        };
        db.write(|tx| tx.upsert_pr(&pr)).unwrap();
    }
    let merge =
        |n: i64| context_of(&b.bash("s2", &landing, &format!("scripts/merge-when-green.sh acme/acme-landing {n}")));
    assert!(!merge(131).contains("is claimed by session"), "its own diff is outside the claim");
    assert!(merge(132).contains("repo:acme-landing src/blog/** is claimed"), "{}", merge(132));

    // `loom pr merge` gives the same warning itself, whichever way the PR is named, and still runs the script.
    for (spec, warned) in [
        ("acme/acme-landing#132", true),
        ("acme-landing#132", true),
        ("https://github.com/acme/acme-landing/pull/132", true),
        ("acme/acme-landing#131", false),
    ] {
        let out = b.cmd(&["pr", "merge", spec, "--", "--help"], &[("LOOM_SESSION", "s2")]).output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(said.contains("repo:acme-landing src/blog/** is claimed"), warned, "{spec}: {said}");
        assert_eq!(out.status.code(), Some(0), "{spec}: a warning, not a refusal: {said}");
    }
}

/// `loom pr merge` refuses a PR another live session claims before anything runs, by whatever name it is given, as
/// the hook refuses the script; the PR's own session may merge it.
#[cfg(unix)]
#[test]
fn pr_merge_refuses_another_live_sessions_pr() {
    let b = Bin::new("orch-merge-claimed");
    let landing = b.clone_dir("acme-landing");
    b.start("s1", &landing);
    b.start("s2", &landing);
    let url = "https://github.com/acme/acme-landing/pull/140";
    b.json(&["session", "claim", "pr", url], &[("LOOM_SESSION", "s1")]);
    let merge = |sid: &str, spec: &str| {
        b.cmd(&["pr", "merge", spec, "--", "--help"], &[("LOOM_SESSION", sid)]).output().unwrap()
    };
    let hook = b.bash("s2", &landing, "scripts/merge-when-green.sh acme/acme-landing 140");
    let reason = hook.pointer("/hookSpecificOutput/permissionDecisionReason").and_then(Value::as_str).unwrap();
    for spec in [url, "acme/acme-landing#140", "acme-landing#140"] {
        let out = merge("s2", spec);
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(5), "{spec}: {said}");
        assert!(said.contains(reason) && out.stdout.is_empty(), "{spec}: the hook's own words, nothing run: {said}");
    }
    let own = merge("s1", url);
    assert_eq!(own.status.code(), Some(0), "its own session: {own:?}");

    // A caller known only by its run is the run's session.
    b.hook(
        "subagent-start",
        json!({"session_id": "s2", "agent_id": "ag-2", "agent_type": "general-purpose", "hook_event_name": "SubagentStart"}),
    );
    let runs = b.json(&["run", "list"], &[]);
    let run = runs.as_array().unwrap().iter().find(|r| r["agent_id"] == "ag-2").unwrap()["id"].as_str().unwrap();
    let out = b.cmd(&["pr", "merge", url, "--", "--help"], &[("LOOM_RUN", run)]).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(5), "{said}");
    assert!(said.contains(reason), "{said}");
}

/// A whole-repo claim warns a push only when the claimer's own worktrees change one of its files, not
/// about every unrelated change in the repo (Umi, M-396716).
#[test]
fn a_repo_claim_warns_only_about_changes_to_the_claimers_files() {
    let b = Bin::new("orch-claim-files");
    let landing = b.clone_dir("acme-landing");
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&landing)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    git(&["init", "-q", "-b", "release"]);
    std::fs::write(landing.join("footer.ts"), "a\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "base"]);
    git(&["update-ref", "refs/remotes/origin/release", "HEAD"]);
    git(&["checkout", "-q", "-b", "item-9-footer"]);
    std::fs::write(landing.join("footer.ts"), "b\n").unwrap();
    git(&["commit", "-qam", "footer"]);
    b.start("s1", &landing);
    b.start("s2", &landing);
    b.json(&["session", "name", "landing blog"], &[("LOOM_SESSION", "s1")]);
    b.json(&["session", "claim", "repo:acme-landing"], &[("LOOM_SESSION", "s1")]);
    let record = |files: &[&str]| {
        let l = ops::overlap::LocalBranch {
            repo: "acme-landing".into(),
            branch: "item-8-blog".into(),
            base: Some("release".into()),
            files: files.iter().map(|f| f.to_string()).collect(),
            session_id: Some("s1".into()),
            head: None,
            at: T0.parse().unwrap(),
        };
        loom::store::Db::open(&b.dir.join("data/loom.db"))
            .unwrap()
            .write(|tx| ops::overlap::record_local(tx, &l))
            .unwrap();
    };
    record(&["blog/post.ts"]);
    assert!(b.bash("s2", &landing, "git push -u origin item-9-footer").is_null(), "unrelated files: no warning");
    record(&["blog/post.ts", "footer.ts"]);
    let warning = context_of(&b.bash("s2", &landing, "git push -u origin item-9-footer"));
    assert!(warning.contains("repo:acme-landing is claimed by session \"landing blog\""), "{warning}");
}

/// A builder starting in a repo hears that repo's top mistake classes in its start context.
#[test]
fn a_new_builder_hears_its_repos_top_mistake_classes() {
    let b = Bin::new("orch-lessons");
    let app = b.clone_dir("acme-app");
    b.start("s1", &app);
    let cfg = loom::config::Config::parse(&std::fs::read_to_string(b.dir.join("loom.toml")).unwrap(), "t").unwrap();
    loom::store::Db::open(&b.dir.join("data/loom.db"))
        .unwrap()
        .write(|tx| {
            let ctx = human().resolve(&*tx, &cfg, T0.parse().unwrap(), Source::Cli)?;
            let a = ops::mistake::Annotation {
                note: Some("two branches took migration 00179".into()),
                detected_by: Some(DetectedBy::Reviewer),
                class: ops::mistake::ClassChoice {
                    class: None,
                    new_class: Some("Migration numbers reused across open branches".into()),
                    scope: None,
                },
                ..Default::default()
            };
            ops::mistake::add(tx, &ctx, MistakeKind::ProcessSkip, None, Some("acme-app".into()), None, &a)
        })
        .unwrap();
    let out = b.hook(
        "subagent-start",
        json!({"session_id": "s1", "agent_id": "ag-77", "agent_type": "general-purpose", "cwd": app,
               "hook_event_name": "SubagentStart"}),
    );
    let ctx = context_of(&out);
    assert!(ctx.contains("top mistake classes") && ctx.contains("Migration numbers reused"), "{ctx}");
}

/// The owner's correction right after a tool call opens a draft linked to that call, never a mistake; a
/// prompt that isn't one opens nothing, and the draft is dropped or confirmed by the session.
#[test]
fn an_owner_correction_drafts_a_mistake_for_the_last_tool_call() {
    let b = Bin::new("orch-correction");
    let app = b.clone_dir("acme-app");
    b.start("s1", &app);
    let post = |id: &str| {
        b.hook(
            "post-tool",
            json!({"session_id": "s1", "cwd": app, "hook_event_name": "PostToolUse", "tool_name": "Bash",
                   "tool_use_id": id, "tool_input": {"command": "git push --force"}, "tool_response": {"stdout": ""}}),
        )
    };
    let prompt = |text: &str| {
        b.hook("context", json!({"session_id": "s1", "hook_event_name": "UserPromptSubmit", "prompt": text}))
    };
    post("toolu_01");
    assert!(!context_of(&prompt("now open the PR")).contains("mistake confirm"), "not a correction");
    let said = context_of(&prompt("No, that's wrong: never force-push release"));
    assert!(said.contains("toolu_01") && said.contains("loom mistake confirm MD-"), "{said}");
    let drafts = b.json(&["mistake", "drafts", "--all"], &[]);
    assert_eq!(drafts[0]["tool_use_id"], "toolu_01");
    assert!(!context_of(&prompt("no, and fix it")).contains("mistake confirm"), "one draft per call");
    let mistakes = b.json(&["mistake", "list"], &[]);
    assert_eq!(mistakes.as_array().map_or(0, |a| a.len()), 0, "a draft is never filed as a fact");
    let id = drafts[0]["id"].as_str().unwrap().to_string();
    b.json(&["mistake", "drop", &id], &[("LOOM_SESSION", "s1")]);
    assert_eq!(b.json(&["mistake", "drafts", "--all"], &[]), json!([]));
}

/// A plan with blocking findings never reaches the owner; once fixed, approving it creates the children
/// with their owners, and `plan show` follows it live against the approved baseline.
#[test]
fn a_plan_with_blocking_findings_is_refused_and_an_approved_one_is_followed_live() {
    let mut env = Env::new("orch-plan-check");
    env.start_session("s1");
    let parent = env.work("Reminders");
    let mut bad = plan_file();
    bad.plan.integration_owner = None;
    bad.items[1].accountable = Some("Team".into());
    bad.items[1].body = "Sends through the mail provider. We need the sending key from the vendor first.".into();
    let err =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::proposal::propose(tx, ctx, &parent, &bad)).unwrap_err();
    for want in ["BLOCK owner", "BLOCK unknown_person:mail", "BLOCK prereq:mail"] {
        assert!(err.message.contains(want), "{want}: {}", err.message);
    }
    let d = env.as_(&session("s1"), |tx, ctx| ops::proposal::propose(tx, ctx, &parent, &plan_file()));
    assert!(
        d.ask.contains("Forecast: likely") && d.ask.contains("Sets the finish date: core → mail → first-reminder"),
        "{}",
        d.ask
    );
    env.as_(&human(), |tx, ctx| ops::proposal::approve(tx, ctx, &parent, &d.id));
    let live = read(&mut env, &human(), |r, ctx| ops::proposal::live(r, ctx, &parent)).unwrap();
    assert_eq!(live.items.len(), 3);
    assert!(live.items.iter().all(|i| i.child.is_some()), "{:?}", live.items);
    assert_eq!(live.items[1].accountable.as_deref(), Some("ana"));
    assert!(live.baseline.is_some() && live.slip.is_some());
    assert_eq!(live.phases[0].checkpoints, vec![("first-reminder".to_string(), false)]);
}

/// The management report of an approved plan comes from live data: status by rule with its reason, dates
/// in plain words, the work by phase, what moved since the last report it was sent, blockers by what they wait on,
/// decisions; a secret in a title never reaches it. Reading it changes nothing; recording it sets the baseline.
#[test]
fn the_management_report_comes_from_live_data_and_says_what_moved() {
    let mut env = Env::new("orch-plan-report");
    env.start_session("s1");
    let parent = env.work("Reminders");
    let mut plan = plan_file();
    plan.items[1].title = "Reminder email ghp_abcdefghijklmnopqrstuvwxyz0123456789 template".into();
    let d = env.as_(&session("s1"), |tx, ctx| ops::proposal::propose(tx, ctx, &parent, &plan));
    env.as_(&human(), |tx, ctx| ops::proposal::approve(tx, ctx, &parent, &d.id));
    let first = read(&mut env, &human(), |r, ctx| ops::report::plan_report(r, ctx, &parent));
    for want in [
        "**Status: Green.** not started",
        "Ready to ship likely **",
        "## First reminder end to end",
        "| Reminder scheduler | owner | Not started |",
        "This is the first report.",
        "## Decisions waiting on the owner",
    ] {
        assert!(first.markdown.contains(want), "{want}:\n{}", first.markdown);
    }
    for jargon in ["P50", "P85", "critical path", "waits on 1"] {
        assert!(!first.markdown.contains(jargon), "{jargon}:\n{}", first.markdown);
    }
    assert!(!first.markdown.contains("ghp_abcdefghij"), "masked:\n{}", first.markdown);
    let again = read(&mut env, &human(), |r, ctx| ops::report::plan_report(r, ctx, &parent));
    assert!(again.markdown.contains("This is the first report."), "reading it sets no baseline");
    env.as_(&human(), |tx, ctx| ops::report::record(tx, ctx, &parent));
    let child = read(&mut env, &human(), |r, _| ops::work::show(r, &parent)).children[0].id.clone();
    env.builder("s1", &child).unwrap();
    let second = read(&mut env, &human(), |r, ctx| ops::report::plan_report(r, ctx, &parent));
    assert!(second.markdown.contains("Reminder scheduler: planned → building"), "{}", second.markdown);
    assert!(!second.markdown.contains("is not in the plan"), "the plan's own children are in it:\n{}", second.markdown);
    env.as_(&human(), |tx, ctx| ops::work::block(tx, ctx, &child, "the vendor's sending domain is not verified yet"));
    let blocked = read(&mut env, &human(), |r, ctx| ops::report::plan_report(r, ctx, &parent));
    assert_eq!(blocked.status, "Amber", "never Green with an open blocker:\n{}", blocked.markdown);
    assert!(
        blocked
            .markdown
            .contains("Reminder scheduler (owner) blocked: the vendor's sending domain is not verified yet"),
        "{}",
        blocked.markdown
    );
}

/// Parts that wait on the same item are one line on their parent, naming the first ids and how many more; parts with
/// a blocker of their own keep their line.
#[test]
fn parts_waiting_on_the_same_thing_are_one_line() {
    let mut env = Env::new("orch-grouped-waits");
    let parent = env.work("Renewal counters");
    let blocker = env.work("The platform's metrics port");
    let mut waiting = Vec::new();
    for n in 0..7 {
        waiting.push(env.work_with(WorkCreate {
            title: format!("Chart counter {n}"),
            parent_id: Some(parent.clone()),
            blocked_by: vec![blocker.clone()],
            ..Default::default()
        }));
    }
    let own = env.work_with(WorkCreate { title: "Docs".into(), parent_id: Some(parent.clone()), ..Default::default() });
    env.as_(&human(), |tx, ctx| ops::work::block(tx, ctx, &own, "the writer is away"));
    let waits = read(&mut env, &human(), |r, ctx| {
        let w = ops::need_work(r, &parent)?;
        ops::standing::waits(r, ctx.cfg, ctx.now, &w)
    });
    assert_eq!(waits.len(), 2, "{waits:?}");
    let ids = waiting[..5].join(", ");
    assert!(waits[0].starts_with(&format!("7 sub-items ({ids} and 2 more) waits on \"The platform")), "{waits:?}");
    assert!(waits[1].contains(&format!("({own}) blocked: the writer is away")), "{waits:?}");
}

/// One verdict per item. A part blocked by a note and a part waiting on its sibling read the same on the
/// parent's standing (the item page's Facts), its progress row, `today` and the report's Blocked list: never "waits
/// on nothing" beside a blocked part, never "Blocked: Nothing" beside "W7 waits on W6".
#[test]
fn blocked_reads_the_same_on_every_surface() {
    let mut env = Env::new("orch-one-verdict");
    let parent = env.work("Renewal counters");
    let make = |env: &mut Env, title: &str, blocked_by: Vec<String>| {
        env.work_with(WorkCreate {
            title: title.into(),
            parent_id: Some(parent.clone()),
            blocked_by,
            ..Default::default()
        })
    };
    let first = make(&mut env, "Expose the renewal counter", Vec::new());
    let second = make(&mut env, "Chart the counter", vec![first.clone()]);
    env.as_(&human(), |tx, ctx| ops::work::block(tx, ctx, &first, "the platform team opens port 9102"));
    let standing = read(&mut env, &human(), |r, ctx| {
        let w = ops::need_work(r, &parent)?;
        ops::standing::of(r, ctx.cfg, ctx.now, &w)
    });
    let note = format!("sub-item \"Expose the renewal counter\" ({first}) blocked: the platform team opens port 9102");
    let order = format!("waits on \"Expose the renewal counter\" ({first}), held by");
    assert_eq!(standing.waits.len(), 2, "{:?}", standing.waits);
    assert_eq!(standing.waits[0], note);
    assert!(
        standing.waits[1].starts_with(&format!("sub-item \"Chart the counter\" ({second}) {order}")),
        "{:?}",
        standing.waits
    );
    let row = read(&mut env, &human(), |r, ctx| ops::epic_rows::row(r, ctx, &parent)).expect("an epic row");
    assert!(
        row.reasons.contains(&note),
        "the progress row says the part's blocker in the same words: {:?}",
        row.reasons
    );
    let today = read(&mut env, &human(), |r, ctx| ops::today::today(r, ctx));
    let blocked = today.answers.iter().find(|a| a.question == ops::today::Question::Blocked).unwrap();
    assert!(blocked.text.contains(&order), "{}", blocked.text);
}

/// 12 of 13 epics had no date because nobody proposed a plan. A big epic without an approved plan names who
/// owes it, and the plan nudge fires when a prompt names it; a small one stays quiet.
#[test]
fn a_big_unplanned_epic_names_who_owes_the_plan_and_is_nudged() {
    let mut env = Env::new("orch-plan-nudge");
    let epic = |env: &mut Env, title: &str, parts: usize| {
        let e = env.work(title);
        for n in 0..parts {
            env.work_with(WorkCreate {
                title: format!("{title} {n}"),
                parent_id: Some(e.clone()),
                ..Default::default()
            });
        }
        e
    };
    let big = epic(&mut env, "Support console", 3);
    let small = epic(&mut env, "One fix", 2);
    let row = read(&mut env, &human(), |r, ctx| ops::epic_rows::row(r, ctx, &big)).unwrap();
    assert_eq!(row.when, "no date yet: Owner owes the plan");
    let nudge =
        read(&mut env, &human(), |r, ctx| ops::epic_rows::plan_nudge(r, ctx, &big, &ops::proposal::open(r, ctx)?))
            .expect("a nudge");
    assert!(
        nudge.contains(&format!("loom work decompose {big} --plan")) && nudge.contains("Owner owes the plan"),
        "{nudge}"
    );
    assert!(
        read(&mut env, &human(), |r, ctx| ops::epic_rows::plan_nudge(r, ctx, &small, &ops::proposal::open(r, ctx)?))
            .is_none()
    );
}

/// A PR row in acme-domains by the owner, as sync writes it.
fn pr_row(n: i64, work: Option<&str>, state: PrState, at: loom::clock::Ts) -> Pr {
    Pr {
        url: format!("https://github.com/acme/acme-domains/pull/{n}"),
        repo: "acme/acme-domains".into(),
        number: n,
        author_id: Some("owner".into()),
        branch: Some(format!("b{n}")),
        base: Some("release".into()),
        work_id: work.map(str::to_string),
        also_work: Vec::new(),
        title: Some(format!("pr {n}")),
        state,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Success,
        checks: json!([]),
        head_sha: Some(format!("aaaaaaa000{n}")),
        merge_sha: (state == PrState::Merged).then(|| format!("bbbbbbb000{n}")),
        opened_at: Some(at),
        merged_at: (state == PrState::Merged).then_some(at),
        synced_at: at,
        detail: Default::default(),
    }
}

/// A person's queue is their open PRs on open items touched lately, never every PR left open:
/// 14 of the owner's 17 open PRs linked no item, and the false queue made an epic at risk.
#[test]
fn only_live_open_prs_on_open_items_count_as_queued_work() {
    let mut env = Env::new("orch-queue-prs");
    let parent = env.work("Reminders");
    let open_item = env.work("Open item");
    let shipped = env.work("Dropped item");
    env.as_(&human(), |tx, ctx| ops::work::cancel(tx, ctx, &shipped, "done elsewhere"));
    let now = env.now();
    let old = now.minus(std::time::Duration::from_secs(20 * 86_400));
    let mut stale = pr_row(4, Some(&open_item), PrState::Open, old);
    stale.detail.updated_at = Some(old);
    for row in [
        pr_row(1, Some(&open_item), PrState::Open, now),
        pr_row(2, None, PrState::Open, now),
        pr_row(3, Some(&open_item), PrState::Draft, now),
        stale,
        pr_row(5, Some(&shipped), PrState::Open, now),
    ] {
        env.as_(&human(), |tx, _| tx.upsert_pr(&row));
    }
    let facts = read(&mut env, &human(), |r, ctx| ops::plan_facts::facts(r, ctx.cfg, &parent, &plan_file(), ctx.now));
    assert_eq!(facts.load.get("owner").copied(), Some(1.0), "{:?}", facts.load);
}

/// `loom next` offered a domains developer a staff login, a dunning and a trademark item. Run inside a repo
/// it offers that repo's items; a teammate sees their own; `--all` (an empty scope) is the whole queue.
#[test]
fn next_offers_the_callers_repo_and_a_teammates_own_items() {
    let mut env = Env::new("orch-next-scope");
    let make = |env: &mut Env, title: &str, repo: &str, who: &str| {
        env.work_with(loom::domain::input::WorkCreate {
            title: title.into(),
            repo: Some(repo.into()),
            accountable_id: Some(who.into()),
            ..Default::default()
        })
    };
    let app = make(&mut env, "Staff login", "acme-app", "owner");
    let mine = make(&mut env, "Transfer lock", "acme-domains", "ana");
    let theirs = make(&mut env, "Renewal prices", "acme-domains", "owner");
    let scoped = |env: &mut Env, who: &loom::cli::app::Caller, repo: Option<&str>| {
        read(env, who, |r, ctx| {
            ops::next::scoped(r, ctx, 10, &ops::next::Scope::of_caller(ctx, repo.map(str::to_string)))
        })
    };
    let s = scoped(&mut env, &human(), Some("acme-domains"));
    let (n, hidden) = (s.next, s.hidden);
    let got: Vec<&str> = n.items.iter().map(|i| i.work_id.as_str()).collect();
    assert_eq!((got.len(), hidden), (2, 1), "the owner in the domains repo: its two items");
    assert!(got.contains(&mine.as_str()) && got.contains(&theirs.as_str()) && !got.contains(&app.as_str()));
    let ana = loom::cli::app::Caller { actor_id: Some("ana".into()), ..Default::default() };
    let n = scoped(&mut env, &ana, Some("acme-domains")).next;
    assert_eq!(n.items.iter().map(|i| i.work_id.clone()).collect::<Vec<_>>(), vec![mine.clone()], "a teammate's own");
    let all = read(&mut env, &human(), |r, ctx| ops::next::scoped(r, ctx, 10, &Default::default()));
    assert_eq!((all.next.items.len(), all.hidden), (3, 0));

    // What is broken in the caller's repo comes first, red CI before urgent before the rest, and `--claim`
    // takes from the same scope as the list.
    let red = make(&mut env, "Saved-card payments", "acme-domains", "owner");
    let urgent = env.work_with(loom::domain::input::WorkCreate {
        title: "Expired session loop".into(),
        repo: Some("acme-domains".into()),
        priority: Some(Priority::Urgent),
        ..Default::default()
    });
    let mut row = pr_row(9, Some(&red), PrState::Merged, env.now());
    row.ci = CiState::Failure;
    env.as_(&human(), |tx, _| tx.upsert_pr(&row));
    let s = scoped(&mut env, &human(), Some("acme-domains"));
    let got: Vec<(&str, &str)> = s.next.items.iter().map(|i| (i.work_id.as_str(), i.reason.as_str())).collect();
    assert_eq!(&got[..2], &[(red.as_str(), "red CI"), (urgent.as_str(), "ready")], "{got:?}");
    env.start_session("s1");
    let domains = ops::next::Scope { repo: Some("acme-domains".into()), ..Default::default() };
    let claimed = env.as_(&session("s1"), |tx, ctx| ops::next::claim_next(tx, ctx, 10, &domains));
    assert_eq!(claimed.claimed.map(|c| c.target), Some(red.clone()), "--claim honours the list's scope");
    env.start_session("s2");
    let other = env.as_(&session("s2"), |tx, ctx| ops::next::claim_next(tx, ctx, 10, &domains));
    let fixes: Vec<&str> =
        other.next.items.iter().filter(|i| i.reason == "red CI").map(|i| i.work_id.as_str()).collect();
    assert!(fixes.is_empty(), "a red item another live session claims isn't put first: {fixes:?}");
    assert_eq!(other.claimed.map(|c| c.target), Some(urgent.clone()), "the claim walks on to the next free item");
    let app_only = env.as_(&session("s1"), |tx, ctx| {
        ops::next::claim_next(tx, ctx, 10, &ops::next::Scope { repo: Some("acme-app".into()), ..Default::default() })
    });
    assert_eq!(app_only.claimed.map(|c| c.target), Some(app.clone()), "never an item outside the scope");
}

/// Nobody could say who was overloaded (Hoshi held ten items, found by counting `room who`), and "waits on
/// ITEM-442" named an item, not who holds it. Load per session and person, flagged over `load.max_items`, and the
/// blocked line names the holder.
#[test]
fn load_per_session_and_person_flags_overload_and_blocked_names_who() {
    let mut env = Env::new("orch-load");
    env.start_session("s1");
    env.as_(&session("s1"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "Hoshi"));
    let mut held = Vec::new();
    for i in 0..7 {
        let w = env.work(&format!("Item {i}"));
        env.as_(&session("s1"), |tx, ctx| {
            ops::claim::claim(tx, ctx, ClaimKind::Work, &w, ClaimHow::Explicit, Some("s1"))
        });
        held.push(w);
    }
    let epic = env.work("Epic of the waiting part");
    let waiting = env.work_with(loom::domain::input::WorkCreate {
        title: "Waits on Hoshi's".into(),
        blocked_by: vec![held[0].clone()],
        parent_id: Some(epic.clone()),
        ..Default::default()
    });
    let team = read(&mut env, &human(), |r, ctx| ops::load::team(r, ctx));
    let hoshi = team.sessions.iter().find(|l| l.name == "Hoshi").expect("its load");
    assert_eq!((hoshi.open.len(), hoshi.over), (7, true), "{hoshi:?}");
    let owner = team.people.iter().find(|l| l.name == "Owner").expect("the owner holds what no session took");
    assert_eq!(
        (owner.open.clone(), owner.over),
        (vec![waiting.clone()], false),
        "items Hoshi claims are Hoshi's, and an epic counts through its parts, not again: {epic}"
    );
    let today = read(&mut env, &human(), |r, ctx| ops::today::today(r, ctx));
    let say = |q: ops::today::Question| today.answers.iter().find(|a| a.question == q).unwrap().text.clone();
    let load = say(ops::today::Question::Load);
    assert!(load.contains("Hoshi (AI agent session) works on 7 open items"), "{load}");
    assert!(load.contains("Owner (person) 1"), "ITEM-507: humans count, each name labelled: {load}");
    let blocked = say(ops::today::Question::Blocked);
    let names = format!("\"Waits on Hoshi's\" ({waiting}) waits on \"Item 0\" ({})", held[0]);
    assert!(blocked.contains(&names) && blocked.contains("held by Hoshi"), "{blocked}");
}

/// An active owner rule that approves plans in its scope stands for the owner's approval of
/// `work decompose --apply`, recorded as the approval's provenance; outside its scope or words it doesn't.
#[test]
fn an_owner_rule_approves_a_plan_in_its_scope_and_is_its_provenance() {
    let mut env = Env::new("orch-rule-approves");
    env.start_session("s1");
    let parent = env.work("Expiry alerts");
    let elsewhere = env.work_with(loom::domain::input::WorkCreate {
        title: "Billing export".into(),
        repo: Some("acme-billing".into()),
        ..Default::default()
    });
    let rule = env.as_(&human(), |tx, ctx| {
        ops::rule::add(
            tx,
            ctx,
            &ops::rule::NewRule {
                text: "Plan approvals for acme-app's own work are the agents' call".into(),
                source: "the owner, in a session: approve plans yourselves".into(),
                scope: "repo:acme-app".into(),
                when_words: vec!["plan".into()],
                answer: Some("Approve".into()),
                ..Default::default()
            },
        )
    });
    let plan = plan_file();
    let d = env.as_(&session("s1"), |tx, ctx| ops::proposal::propose(tx, ctx, &parent, &plan));
    let applied = env.as_(&session("s1"), |tx, ctx| ops::work::decompose(tx, ctx, &parent, None, Some(&d.id)));
    assert!(applied.applied && applied.items.len() == 3);
    let d = env.as_(&human(), |tx, _| ops::decide::get(tx, &d.id));
    assert_eq!(d.answer.as_deref(), Some("Approve"));
    let from = d.answer_from.clone().unwrap();
    assert_eq!(from.via, AnswerVia::Rule, "the rule answered, never the owner");
    assert!(from.context.as_deref().is_some_and(|c| c.starts_with(&rule.id)), "{from:?}");
    let decomposed = env.db.read(|r| {
        r.events(&loom::store::EventQuery {
            kinds: vec![ty::WORK_DECOMPOSED.into()],
            work_id: Some(parent.clone()),
            ..Default::default()
        })
    });
    assert_eq!(decomposed.unwrap()[0].data["rule"], json!(rule.id), "the rule is the approval's provenance");

    // Another repo is outside the rule's scope: still the owner's.
    let other = env.as_(&session("s1"), |tx, ctx| ops::proposal::propose(tx, ctx, &elsewhere, &plan));
    let err = env
        .try_as(&session("s1"), Source::Cli, |tx, ctx| ops::work::decompose(tx, ctx, &elsewhere, None, Some(&other.id)))
        .unwrap_err();
    assert_eq!(err.exit, 3, "{}", err.message);
    // The owner's own Change-it is never overridden by the rule.
    let second = env.work("Renewal reminders");
    let mine = env.as_(&session("s1"), |tx, ctx| ops::proposal::propose(tx, ctx, &second, &plan));
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &mine.id, "Change it: one item is enough"));
    let err = env
        .try_as(&session("s1"), Source::Cli, |tx, ctx| ops::work::decompose(tx, ctx, &second, None, Some(&mine.id)))
        .unwrap_err();
    assert_eq!(err.exit, 3);
}

/// A rule scoped to "loom" covers loom's own repo, named by the owner (the `rules.loom_repo` setting or
/// `[settings]`): it approves a plan there, and nowhere else. An install record, which an
/// agent can write, never names it.
#[test]
fn a_loom_scoped_rule_approves_a_plan_on_an_item_in_looms_repo() {
    let mut env = Env::new("orch-loom-rule");
    // As in a config that never set it: the setting is not registered in most configs, which is the bug.
    env.cfg.settings.remove("rules.loom_repo");
    env.start_session("s1");
    let parent = env.work("Board speed");
    let elsewhere = env.work_with(loom::domain::input::WorkCreate {
        title: "Billing export".into(),
        repo: Some("acme-billing".into()),
        ..Default::default()
    });
    env.as_(&human(), |tx, ctx| {
        ops::rule::add(
            tx,
            ctx,
            &ops::rule::NewRule {
                text: "Agents approve plans for loom's own work".into(),
                source: "the owner: agents approve loom plans".into(),
                scope: "loom".into(),
                when_words: vec!["plan".into()],
                answer: Some("Approve".into()),
                ..Default::default()
            },
        )
    });
    let plan = plan_file();
    let before = env.as_(&session("s1"), |tx, ctx| ops::proposal::propose(tx, ctx, &parent, &plan));
    let err = env
        .try_as(&session("s1"), Source::Cli, |tx, ctx| ops::work::decompose(tx, ctx, &parent, None, Some(&before.id)))
        .unwrap_err();
    assert_eq!(err.exit, 3, "no install recorded yet: loom's repo is unknown: {}", err.message);
    // loom's install record names its repo (owner/name); acme-app is that repo's key.
    let shipped = env.work("An earlier loom change");
    env.emit(&human(), Source::Cli, move |ctx| {
        loom::domain::event::NewEvent::new(ty::INSTALL_RECORDED, &ctx.actor.id, Source::Cli)
            .work(Some(&shipped))
            .subject("acme/acme-app@abc1234")
            .data(json!({"repo": "acme/acme-app", "sha": "abc1234", "prs": []}))
    });
    let still = env
        .try_as(&session("s1"), Source::Cli, |tx, ctx| ops::work::decompose(tx, ctx, &parent, None, Some(&before.id)))
        .unwrap_err();
    assert_eq!(still.exit, 3, "an install record names no repo loom's: {}", still.message);
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, "rules.loom_repo", Some("acme-app"), None));
    let applied = env.as_(&session("s1"), |tx, ctx| ops::work::decompose(tx, ctx, &parent, None, Some(&before.id)));
    assert!(applied.applied, "the loom rule approves a plan on loom's own repo");
    let other = env.as_(&session("s1"), |tx, ctx| ops::proposal::propose(tx, ctx, &elsewhere, &plan));
    let err = env
        .try_as(&session("s1"), Source::Cli, |tx, ctx| ops::work::decompose(tx, ctx, &elsewhere, None, Some(&other.id)))
        .unwrap_err();
    assert_eq!(err.exit, 3, "another repo is not loom's");
}

/// A prompt submitted by a program (here the test, as `claude -p` or `codex exec` would be: no
/// interactive agent session in a terminal above the hook) answers nothing, and the session is told why; a
/// subagent's prompt answers nothing either.
#[test]
fn a_prompt_no_person_typed_answers_nothing() {
    let b = Bin::new("orch-typed-approval");
    let cwd = b.clone_dir("acme-landing");
    b.start("s1", &cwd);
    let one = b.json(&["decide", "ask", "Rotate the staging key?", "Yes or no", "the deploy"], &[]);
    let two = b.json(&["decide", "ask", "Drop the old bucket?", "Yes or no", "the cleanup"], &[]);
    let (one, two) = (one["id"].as_str().unwrap().to_string(), two["id"].as_str().unwrap().to_string());
    let sub = json!({"session_id": "s1", "agent_id": "ag-1", "hook_event_name": "UserPromptSubmit",
                     "prompt": format!("{two} yes")});
    b.hook("context", sub);
    let said = context_of(&b.hook(
        "context",
        json!({"session_id": "s1", "hook_event_name": "UserPromptSubmit", "prompt": format!("approve {one}")}),
    ));
    assert!(said.contains(&format!("answers {one} but was not recorded as the owner's")), "{said}");
    let state = |id: &str| b.json(&["decide", "show", id], &[])["state"].as_str().unwrap_or_default().to_string();
    assert_eq!(state(&one), "open");
    assert_eq!(state(&two), "open", "a subagent's prompt is not the owner's");
}

/// Two spawns of one agent type started in the other order: each run takes the kind and item its own prompt
/// names by its first tool call, though SubagentStart (no prompt, no transcript yet) matched them crosswise.
#[test]
fn spawns_started_out_of_order_each_get_their_own_kind_and_item() {
    let b = Bin::new("orch-spawn-pairing");
    let app = b.clone_dir("acme-app");
    b.start("s1", &app);
    let s1 = [("LOOM_SESSION", "s1")];
    let item = |title: &str| {
        let made = b.json(&["work", "new", title, "--repo", "app", "--type", "feature"], &s1);
        made.pointer("/work/id").or(made.get("id")).and_then(Value::as_str).unwrap().to_string()
    };
    let (build, review) = (item("Invoice export"), item("Receipts page"));
    let session_transcript = b.dir.join("s1.jsonl");
    let prompts = [
        ("tu-build", "ag-build", format!("Work: {build}\n\nBuild the invoice export and open a PR.")),
        ("tu-review", "ag-review", format!("Work: {review}\nKind: reviewer\n\nReview the receipts page PR.")),
    ];
    for (tool_use, _, prompt) in &prompts {
        b.hook(
            "pre-agent",
            json!({"session_id": "s1", "cwd": app, "hook_event_name": "PreToolUse", "tool_name": "Agent",
                   "tool_use_id": tool_use, "tool_input": {"subagent_type": "general-purpose", "prompt": prompt,
                   "description": "spawn"}}),
        );
    }
    for (_, agent, prompt) in prompts.iter().rev() {
        b.hook(
            "subagent-start",
            json!({"session_id": "s1", "agent_id": agent, "agent_type": "general-purpose", "cwd": app,
                   "transcript_path": session_transcript, "hook_event_name": "SubagentStart"}),
        );
        let path = b.dir.join(format!("s1/subagents/agent-{agent}.jsonl"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let lines = [
            json!({"type": "attachment", "agentId": agent, "isSidechain": true}),
            json!({"type": "user", "agentId": agent, "message": {"role": "user", "content": prompt}}),
        ];
        std::fs::write(&path, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    }
    for (tool_use, agent, _) in &prompts {
        b.hook(
            "pre-bash",
            json!({"session_id": "s1", "agent_id": agent, "agent_type": "general-purpose", "cwd": app,
                   "transcript_path": session_transcript, "hook_event_name": "PreToolUse", "tool_name": "Bash",
                   "tool_use_id": format!("{tool_use}-ls"), "tool_input": {"command": "ls"}}),
        );
    }
    let runs = b.json(&["run", "list"], &[]);
    let of = |agent: &str| {
        let run = runs.as_array().unwrap().iter().find(|r| r["agent_id"] == agent).unwrap();
        (run["kind"].as_str().unwrap().to_string(), run["work_id"].as_str().unwrap_or_default().to_string())
    };
    assert_eq!(of("ag-build"), ("builder".to_string(), build));
    assert_eq!(of("ag-review"), ("reviewer".to_string(), review));
}

/// Two spawns whose subagents start in the other order, so each start takes the other's spawn.
struct Crossed {
    b: Bin,
    app: PathBuf,
    build: String,
    review: String,
}

impl Crossed {
    fn new(name: &str) -> Crossed {
        let b = Bin::new(name);
        let app = b.clone_dir("acme-app");
        b.start("s1", &app);
        let s1 = [("LOOM_SESSION", "s1")];
        let item = |title: &str| {
            let made = b.json(&["work", "new", title, "--repo", "app", "--type", "feature"], &s1);
            made.pointer("/work/id").or(made.get("id")).and_then(Value::as_str).unwrap().to_string()
        };
        let (build, review) = (item("Invoice export"), item("Receipts page"));
        Crossed { b, app, build, review }
    }

    /// Spawns `(tool use, agent, prompt)` in order, starts them in reverse, writes each transcript from `lines` and,
    /// with `meta`, the `.meta.json` naming its Agent call, then runs one tool call each; each agent's (kind, item).
    fn run(&self, spawns: &[(&str, &str, String)], lines: &dyn Fn(&str, &str) -> Vec<Value>, meta: bool) -> Runs {
        self.start(spawns, lines, meta);
        for (tool_use, agent, _) in spawns {
            self.call(agent, &format!("{tool_use}-ls"));
        }
        Runs(self.b.json(&["run", "list"], &[]))
    }

    /// The spawns and starts of `run`, without their first tool calls.
    fn start(&self, spawns: &[(&str, &str, String)], lines: &dyn Fn(&str, &str) -> Vec<Value>, meta: bool) {
        let (b, app) = (&self.b, &self.app);
        let session_transcript = b.dir.join("s1.jsonl");
        for (tool_use, _, prompt) in spawns {
            b.hook(
                "pre-agent",
                json!({"session_id": "s1", "cwd": app, "hook_event_name": "PreToolUse", "tool_name": "Agent",
                       "tool_use_id": tool_use, "tool_input": {"subagent_type": "general-purpose", "prompt": prompt,
                       "description": "spawn"}}),
            );
        }
        for (tool_use, agent, prompt) in spawns.iter().rev() {
            b.hook(
                "subagent-start",
                json!({"session_id": "s1", "agent_id": agent, "agent_type": "general-purpose", "cwd": app,
                       "transcript_path": session_transcript, "hook_event_name": "SubagentStart"}),
            );
            let path = b.dir.join(format!("s1/subagents/agent-{agent}.jsonl"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let text: String = lines(agent, prompt).iter().map(|l| format!("{l}\n")).collect();
            std::fs::write(&path, text).unwrap();
            if meta {
                let meta = json!({"agentType": "general-purpose", "toolUseId": tool_use});
                std::fs::write(path.with_extension("meta.json"), meta.to_string()).unwrap();
            }
        }
    }

    /// `agent`'s Bash call `ls` as PreToolUse sees it; the hook's answer.
    fn call(&self, agent: &str, tool_use: &str) -> Value {
        self.b.hook(
            "pre-bash",
            json!({"session_id": "s1", "agent_id": agent, "agent_type": "general-purpose", "cwd": self.app,
                   "transcript_path": self.b.dir.join("s1.jsonl"), "hook_event_name": "PreToolUse",
                   "tool_name": "Bash", "tool_use_id": tool_use, "tool_input": {"command": "ls"}}),
        )
    }

    fn spawns(&self, review: String) -> Vec<(&'static str, &'static str, String)> {
        let build = format!("Work: {}\n\nBuild the invoice export and open a PR.", self.build);
        vec![("tu-build", "ag-build", build), ("tu-review", "ag-review", review)]
    }
}

struct Runs(Value);

impl Runs {
    fn of(&self, agent: &str) -> (String, String) {
        let run = self.0.as_array().unwrap().iter().find(|r| r["agent_id"] == agent).unwrap();
        (run["kind"].as_str().unwrap().to_string(), run["work_id"].as_str().unwrap_or_default().to_string())
    }
}

fn said(agent: &str, content: Value) -> Value {
    json!({"type": "user", "agentId": agent, "message": {"role": "user", "content": content}})
}

fn attachment(agent: &str) -> Value {
    json!({"type": "attachment", "agentId": agent, "isSidechain": true})
}

/// A run is paired with its own spawn by the Agent call id in its `.meta.json`, though its transcript has no prompt.
#[test]
fn the_agent_call_id_pairs_a_run_exactly() {
    let c = Crossed::new("orch-pair-exact");
    let spawns = c.spawns(format!("Work: {}\nKind: reviewer\n\nReview the receipts page PR.", c.review));
    let runs = c.run(&spawns, &|agent, _| vec![attachment(agent)], true);
    assert_eq!(runs.of("ag-build"), ("builder".to_string(), c.build.clone()));
    assert_eq!(runs.of("ag-review"), ("reviewer".to_string(), c.review.clone()));
}

/// With no call id, a prompt that names no kind or item takes neither from the spawn its start guessed.
#[test]
fn a_prompt_naming_no_kind_keeps_nothing_from_a_guessed_spawn() {
    let c = Crossed::new("orch-pair-closed");
    let spawns = c.spawns("Summarise the changelog.".to_string());
    let runs = c.run(&spawns, &|agent, prompt| vec![said(agent, json!(prompt))], false);
    assert_eq!(runs.of("ag-review"), ("other".to_string(), String::new()), "not the builder's kind or item");
    assert_eq!(runs.of("ag-build"), ("builder".to_string(), c.build.clone()));
}

/// A fork's prompt is its directive, after Claude Code's boilerplate block.
#[test]
fn a_fork_takes_the_kind_and_item_its_directive_names() {
    let c = Crossed::new("orch-pair-fork");
    let spawns = c.spawns(format!("Work: {}\nKind: reviewer\n\nReview the receipts page PR.", c.review));
    let fork = |agent: &str, prompt: &str| {
        let rules = "You are a worker fork.\n\nHard rules:\n- one\n- two\n- three\n- four\n- five\n";
        let text = format!("<fork-boilerplate>\n{rules}</fork-boilerplate>\n\nYour directive: {prompt}");
        let content = json!([{"type": "tool_result", "tool_use_id": "tu-parent", "content": "ok"},
                             {"type": "text", "text": text}]);
        vec![attachment(agent), said(agent, content)]
    };
    let runs = c.run(&spawns, &fork, false);
    assert_eq!(runs.of("ag-review"), ("reviewer".to_string(), c.review.clone()));
    assert_eq!(runs.of("ag-build"), ("builder".to_string(), c.build.clone()));
}

/// The prompt is found however many lines the runtime writes before it.
#[test]
fn a_prompt_after_many_attachment_lines_still_pairs() {
    let c = Crossed::new("orch-pair-late");
    let spawns = c.spawns(format!("Work: {}\nKind: reviewer\n\nReview the receipts page PR.", c.review));
    let late = |agent: &str, prompt: &str| {
        let mut lines: Vec<Value> = (0..30).map(|_| attachment(agent)).collect();
        lines.push(said(agent, json!(prompt)));
        lines
    };
    let runs = c.run(&spawns, &late, false);
    assert_eq!(runs.of("ag-review"), ("reviewer".to_string(), c.review.clone()));
    assert_eq!(runs.of("ag-build"), ("builder".to_string(), c.build.clone()));
}

/// Runs `command` as Claude Code's Bash tool does: a shell, the child of the runtime (this test, as `CLAUDE_PID`),
/// that evals it; `runtime` stands in for another process.
fn run_as_tool(b: &Bin, command: &str, runtime: Option<u32>) {
    let bin = Path::new(env!("CARGO_BIN_EXE_loom")).parent().unwrap().display().to_string();
    let quoted = command.replace('\'', r#"'"'"'"#);
    let script = format!("true && eval '{quoted}' < /dev/null && pwd -P >| /dev/null");
    let mut sh = Command::new("/bin/sh");
    sh.args(["-c", &script])
        .env("LOOM_DB", b.dir.join("data/loom.db"))
        .env("LOOM_CONFIG", b.dir.join("loom.toml"))
        .env("LOOM_NOW", T0)
        .env("CLAUDE_CODE_SESSION_ID", "s1")
        .env("CLAUDE_PID", runtime.unwrap_or_else(std::process::id).to_string())
        .env("PATH", format!("{bin}:/usr/bin:/bin"));
    for v in ["LOOM_SESSION", "LOOM_AGENT", "LOOM_RUN", "LOOM_ACTOR", "CLAUDECODE", "CODEX_THREAD_ID"] {
        sh.env_remove(v);
    }
    let out = sh.output().unwrap();
    assert!(out.status.success(), "{command}: {}", String::from_utf8_lossy(&out.stderr));
}

/// `agent`'s Bash call in flight, as PreToolUse records it.
fn in_flight(c: &Crossed, tool_use: &str, agent: Option<&str>, command: &str) {
    let mut input = json!({"session_id": "s1", "cwd": c.app, "hook_event_name": "PreToolUse", "tool_name": "Bash",
                           "tool_use_id": tool_use, "tool_input": {"command": command}});
    if let Some(a) = agent {
        input["agent_id"] = json!(a);
        input["agent_type"] = json!("general-purpose");
    }
    c.b.hook("pre-bash", input);
}

/// The kind of the run each evidence row was filed under, by its note.
fn filed(b: &Bin) -> Vec<(String, String)> {
    let q = "select e.body_md as note, r.kind from evidence e join run r on r.id = e.run_id order by e.created_at";
    let rows = b.json(&["db", "query", q], &[]);
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    rows["rows"].as_array().unwrap().iter().map(|r| (text(&r["note"]), text(&r["kind"]))).collect()
}

fn crossed_and_paired(name: &str) -> Crossed {
    let c = Crossed::new(name);
    let review = format!("Work: {}\nKind: reviewer\n\nReview the receipts page PR.", c.review);
    let runs = c.run(&c.spawns(review), &|agent, prompt| vec![said(agent, json!(prompt))], true);
    assert_eq!(runs.of("ag-review").0, "reviewer");
    assert_eq!(runs.of("ag-build").0, "builder");
    c
}

/// A reviewer's `loom evidence add`, run by its own Bash call in a loop or in a heredoc fed to a shell, is filed
/// under the reviewer's run, though the parent has a loom call of its own in flight and the process knows only
/// the session.
#[test]
fn a_subagents_loom_call_is_filed_under_its_own_run() {
    let c = crossed_and_paired("orch-attribute");
    in_flight(&c, "tu-parent-wait", None, "loom wait pid 42");
    let shapes = [
        format!("cd /tmp && for n in loop; do loom evidence add --work {} --kind manual --pass --note $n; done", c.review),
        format!("bash <<'EOF'\ncd /tmp\nloom evidence add --work {} --kind manual --pass --note heredoc\nEOF", c.review),
    ];
    for (i, command) in shapes.iter().enumerate() {
        in_flight(&c, &format!("tu-review-{i}"), Some("ag-review"), command);
        run_as_tool(&c.b, command, None);
    }
    let kinds: Vec<String> = filed(&c.b).into_iter().map(|(_, k)| k).collect();
    assert_eq!(kinds, ["reviewer", "reviewer"], "each filed under the reviewer's run, not the session's");
}

/// A builder that puts a reviewer's command in flight into its own loom call, read from a file or pasted, files
/// its evidence under its own run.
#[test]
fn a_builder_planting_a_reviewers_command_files_as_the_builder() {
    let c = crossed_and_paired("orch-attribute-planted");
    let reviewer = "loom lock run heavy -- cargo test -p loom --test merge";
    in_flight(&c, "tu-review-heavy", Some("ag-review"), reviewer);
    let planted = c.b.dir.join("planted.txt");
    std::fs::write(&planted, reviewer).unwrap();
    let add = format!("loom evidence add --work {} --kind manual --pass --note", c.review);
    let shapes = [format!("{add} \"$(cat {})\"", planted.display()), format!("{add} \"{reviewer}\"")];
    for (i, command) in shapes.iter().enumerate() {
        in_flight(&c, &format!("tu-build-{i}"), Some("ag-build"), command);
        run_as_tool(&c.b, command, None);
    }
    let kinds: Vec<String> = filed(&c.b).into_iter().map(|(_, k)| k).collect();
    assert_eq!(kinds, ["builder", "builder"], "never the reviewer's run");
}

/// A loom process left running after its Bash call ended never reaches the runtime, so it is never taken for
/// the reviewer whose single loom call is in flight.
#[test]
fn a_process_left_running_after_its_call_is_never_a_reviewers() {
    let c = crossed_and_paired("orch-attribute-orphan");
    in_flight(&c, "tu-review-heavy", Some("ag-review"), "loom lock run heavy -- cargo test");
    let gone = 4_194_304;
    run_as_tool(&c.b, &format!("loom evidence add --work {} --kind manual --pass --note late", c.review), Some(gone));
    let kinds: Vec<String> = filed(&c.b).into_iter().map(|(_, k)| k).collect();
    assert_eq!(kinds.len(), 1);
    assert_ne!(kinds[0], "reviewer", "filed under the session, not the reviewer");
}

/// A first tool call whose pairing fails is refused, so nothing runs unpaired; the retry pairs and runs.
#[test]
fn a_call_whose_pairing_fails_is_refused_until_it_pairs() {
    let c = Crossed::new("orch-pair-fault");
    let review = format!("Work: {}\nKind: reviewer\n\nReview the receipts page PR.", c.review);
    c.start(&c.spawns(review), &|agent, prompt| vec![said(agent, json!(prompt))], true);
    let db = c.b.dir.join("data/loom.db");
    loom::store::fault::fail_inserts(&db, "event").unwrap();
    let refused = c.call("ag-review", "tu-1");
    loom::store::fault::clear(&db, "event").unwrap();
    let why = refused.pointer("/hookSpecificOutput/permissionDecisionReason").and_then(Value::as_str);
    assert!(why.is_some_and(|w| w.starts_with("loom is pairing this agent")), "{refused}");
    let retry = c.call("ag-review", "tu-2");
    assert_ne!(retry.pointer("/hookSpecificOutput/permissionDecision"), Some(&json!("deny")), "{retry}");
    let runs = Runs(c.b.json(&["run", "list"], &[]));
    assert_eq!(runs.of("ag-review"), ("reviewer".to_string(), c.review.clone()));
}

/// An Agent call id naming a spawn of another session, or of another agent type, pairs nothing exactly: the
/// agent's own prompt decides.
#[test]
fn a_call_id_naming_anothers_spawn_is_not_taken() {
    let c = Crossed::new("orch-pair-foreign");
    let reviewer_prompt = format!("Work: {}\nKind: reviewer\n\nReview the receipts page PR.", c.review);
    c.b.start("s2", &c.app);
    let spawn = |session: &str, tool_use: &str, agent_type: &str| {
        let input = json!({"session_id": session, "cwd": c.app, "hook_event_name": "PreToolUse", "tool_name": "Agent",
                           "tool_use_id": tool_use, "tool_input": {"subagent_type": agent_type,
                           "prompt": reviewer_prompt, "description": "spawn"}});
        c.b.hook("pre-agent", input);
    };
    spawn("s2", "tu-other-session", "general-purpose");
    spawn("s1", "tu-other-type", "Explore");
    for named in ["tu-other-session", "tu-other-type"] {
        let agent = format!("ag-build-{named}");
        let start = json!({"session_id": "s1", "agent_id": agent, "agent_type": "general-purpose", "cwd": c.app,
                           "transcript_path": c.b.dir.join("s1.jsonl"), "hook_event_name": "SubagentStart"});
        c.b.hook("subagent-start", start);
        let path = c.b.dir.join(format!("s1/subagents/agent-{agent}.jsonl"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let own = format!("Work: {}\n\nBuild the invoice export.", c.build);
        std::fs::write(&path, format!("{}\n", said(&agent, json!(own)))).unwrap();
        let meta = json!({"agentType": "general-purpose", "toolUseId": named});
        std::fs::write(path.with_extension("meta.json"), meta.to_string()).unwrap();
        c.call(&agent, &format!("{named}-ls"));
        let runs = Runs(c.b.json(&["run", "list"], &[]));
        assert_eq!(runs.of(&agent), ("builder".to_string(), c.build.clone()), "{named}");
    }
}
