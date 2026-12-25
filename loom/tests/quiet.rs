//! loom speaks only on a change or a block: the size of what it puts in an agent's context, what a restarted session
//! gets, which messages start a turn, and how an owner question goes out and its answer comes back.

mod common;

use std::path::PathBuf;
use std::process::{Command, Stdio};

use loom::domain::input::DecisionAsk;
use loom::domain::model::{ClaimHow, ClaimKind, DecisionKind, Source};
use loom::domain::ops::carry::{self, Process};
use loom::domain::ops::msg::{self, Kind, Needs, Post};
use loom::domain::ops::{self, briefing};
use serde_json::{Value, json};

use common::{Env, T0, agent, human, session, stand_in, temp_dir};

const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");
const POLICY: &str = include_str!("../../hooks/core-policy.md");

/// A session called `name`.
fn named(env: &mut Env, sid: &str, name: &str) {
    env.start_session(sid);
    env.as_(&session(sid), |tx, ctx| ops::claim::name_session(tx, ctx, None, name));
}

fn end(env: &mut Env, sid: &str) {
    env.as_(&session(sid), |tx, ctx| ops::session::end(tx, ctx, sid, "exit", None));
    env.advance(1);
}

fn say(env: &mut Env, from: &str, to: &str, text: &str) -> String {
    env.as_(&session(from), |tx, ctx| msg::send(tx, ctx, to, text)).id
}

/// The ids of `sid`'s unread messages, once what waits for it is delivered.
fn unread(env: &mut Env, sid: &str) -> Vec<String> {
    env.as_(&session(sid), |tx, ctx| {
        msg::deliver_pending(tx, ctx, sid)?;
        Ok(msg::list(&*tx, ctx.now, sid, false)?.into_iter().map(|m| m.id).collect())
    })
}

fn decision(what: &str) -> DecisionAsk {
    DecisionAsk {
        kind: DecisionKind::Decision,
        what: what.into(),
        ask: format!("{what} Say which."),
        unblocks: "the pricing page".into(),
        options: vec!["Keep".into(), "Drop".into()],
        gate_for: None,
        work_id: None,
    }
}

fn ask(env: &mut Env, sid: &str, what: &str) -> String {
    let input = decision(what);
    env.as_(&session(sid), |tx, ctx| ops::decide::ask(tx, ctx, &input)).id
}

/// The decisions whose answer waits for `sid`.
fn news(env: &mut Env, sid: &str) -> Vec<String> {
    let items = env.as_(&session(sid), |tx, ctx| ops::inbox::list(tx, ctx, sid));
    items.into_iter().filter(|i| i.kind == "decision.answered").filter_map(|i| i.decision_id).collect()
}

/// The always-on policy stays short and names everything only the owner decides.
#[test]
fn the_policy_is_short_and_keeps_every_owner_check() {
    assert!(POLICY.len() <= 1800, "{} bytes", POLICY.len());
    for kept in [
        "prod access",
        "production deploys",
        "Stripe settings",
        "secrets and logins",
        "UI approval before a UI merge",
        "money or pricing rules",
        "material cost",
        "destructive data changes",
        "outside authorization",
        "follow-up items",
        "deleting others' work",
        "never the owner's yes",
        "--critical",
        "--routine",
        "loom evidence add --kind qa_verified",
        "loom room secret",
        "loom lock run release:",
    ] {
        assert!(POLICY.contains(kept), "the policy lost {kept:?}");
    }
}

/// However much a session owns, waits on and was sent, its brief is at most 15 lines and 2.5 KB, and still shows the
/// rules, an open owner question and how to read the rest.
#[test]
fn a_brief_stays_within_its_lines_and_bytes() {
    let mut env = Env::new("quiet-brief");
    named(&mut env, "s1", "Haru");
    named(&mut env, "s2", "Kaze");
    for i in 0..12 {
        let w = env.work(&format!("Part {i} of the pricing page with a title long enough to fill its line"));
        env.as_(&session("s1"), |tx, ctx| {
            ops::claim::claim(tx, ctx, ClaimKind::Work, &w, ClaimHow::Explicit, None)?;
            ops::handoff::write(tx, ctx, &w, &"Next: write the tests, then open the PR. ".repeat(8), false)
        });
        say(&mut env, "s2", "Haru", &format!("note {i}: {}", "the table moved again ".repeat(20)));
        say(&mut env, "s2", "all", &format!("broadcast {i}"));
    }
    let waiting = ask(&mut env, "s1", "Which pricing table stays?");
    let b = env.as_(&session("s1"), |tx, ctx| briefing::brief(tx, ctx, None, false));
    assert!(b.text.lines().count() <= 15 && b.text.len() <= 2560, "{} bytes\n{}", b.text.len(), b.text);
    for kept in [waiting.as_str(), "You own", "more message(s) to you", "`loom room read`"] {
        assert!(b.text.contains(kept), "no {kept:?} in\n{}", b.text);
    }
}

/// A session started in `cwd` by process `pid`, as its start hook records it. It gets `name` unless it kept one.
fn begin(env: &mut Env, sid: &str, name: &str, cwd: &str, pid: i64) {
    begin_as(env, sid, name, cwd, &process(pid));
}

fn process(pid: i64) -> Process {
    Process { host: "mac".into(), pid: Some(pid), started_at: Some(pid * 1_000_000), ..Default::default() }
}

fn begin_as(env: &mut Env, sid: &str, name: &str, cwd: &str, p: &Process) {
    env.as_(&session(sid), |tx, ctx| {
        ops::session::start(tx, ctx, sid, Some(cwd), "startup", None)?;
        carry::on_start(tx, ctx, sid, p)?;
        let data = json!({"host": p.host, "pid": p.pid, "started_at": p.started_at, "job": p.job});
        ops::emit(tx, ctx, ctx.event("session.process").session(Some(sid)).data(data))?;
        if tx.session(sid)?.is_some_and(|s| s.name.is_none()) {
            ops::claim::name_session(tx, ctx, None, name)?;
        }
        Ok(())
    });
    env.advance(1);
}

fn answer(env: &mut Env, id: &str, words: &str) {
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, id, words));
}

/// Whether `sid`, an agent with no words from the owner, may drop the question.
fn may_drop(env: &mut Env, sid: &str, id: &str) -> bool {
    env.try_as(&session(sid), Source::Cli, |tx, ctx| ops::decide::drop(tx, ctx, id, Some("not needed"))).is_ok()
}

/// The answers the app shows as not picked up.
fn waiting(env: &mut Env) -> Vec<String> {
    env.db_read(carry::not_picked_up).into_iter().map(|d| d.id).collect()
}

const PRICING: &str = "Which pricing table stays?";
const FOOTER: &str = "Which footer links go on the help page?";

/// Kaze writes to Haru, who asks the owner two questions, reads the first message and ends. The owner answers the
/// first question.
fn ended_with_open_ends(env: &mut Env) -> (String, String, String) {
    begin(env, "peer", "Kaze", "/work/other", 1);
    begin(env, "old", "Haru", "/work/app", 2);
    let handled = say(env, "peer", "Haru", "handled");
    env.as_(&session("old"), |tx, ctx| msg::ack(tx, ctx, "old", &[handled]));
    let left = say(env, "peer", "Haru", "left unread");
    let (early, late) = (ask(env, "old", PRICING), ask(env, "old", FOOTER));
    end(env, "old");
    answer(env, &early, "Keep");
    (left, early, late)
}

/// `/clear`, another conversation in one process, and a background job started again are the same session: name, mail,
/// answers and rights.
#[test]
fn the_same_process_or_job_is_the_same_session() {
    for (name, p) in [
        ("quiet-clear", Process { cleared: true, ..process(2) }),
        ("quiet-process", Process { started_at: Some(2_001_000), ..process(2) }),
        ("quiet-job", Process { job: Some("job-1".into()), ..process(9) }),
    ] {
        let mut env = Env::new(name);
        begin(&mut env, "peer", "Kaze", "/work/other", 1);
        begin_as(&mut env, "old", "Haru", "/work/app", &Process { job: Some("job-1".into()), ..process(2) });
        let left = say(&mut env, "peer", "Haru", "left unread");
        let (early, late) = (ask(&mut env, "old", PRICING), ask(&mut env, "old", FOOTER));
        end(&mut env, "old");
        answer(&mut env, &early, "Keep");
        // Another folder: only the process or the job links them.
        begin_as(&mut env, "new", "Sora", "/work/elsewhere", &p);
        assert_eq!(env.db_read(|r| r.session("new")).unwrap().name.as_deref(), Some("Haru"));
        assert_eq!(unread(&mut env, "new"), vec![left]);
        assert_eq!(news(&mut env, "new"), vec![early]);
        assert!(may_drop(&mut env, "new", &late), "its own question");
    }
}

/// A restart in the folder gets the unread mail and the answers at once, now and later, told who asked. It acts on an
/// answer, but another session's open question isn't its to drop.
#[test]
fn a_restart_in_the_same_folder_gets_what_was_left() {
    let mut env = Env::new("quiet-folder");
    let (left, early, late) = ended_with_open_ends(&mut env);
    let held = say(&mut env, "peer", "Haru", "sent while Haru was gone");
    assert_eq!(waiting(&mut env), vec![early.clone()], "the app shows it");
    begin(&mut env, "new", "Sora", "/work/app/", 3);
    let mut got = unread(&mut env, "new");
    got.sort();
    assert_eq!(got, vec![left, held], "nothing it handled");
    let items = env.as_(&session("new"), |tx, ctx| ops::inbox::list(tx, ctx, "new"));
    let told = items.iter().find(|i| i.decision_id.as_ref() == Some(&early)).unwrap();
    assert!(told.text.contains("asked by Haru, which has ended"), "{}", told.text);
    let b = env.as_(&session("new"), |tx, ctx| briefing::brief(tx, ctx, None, false));
    assert!(b.text.contains("asked by Haru") && b.text.contains("some were for Haru, which ended here"), "{}", b.text);
    assert!(!may_drop(&mut env, "new", &late), "only with the owner's words");
    let answers = env.try_as(&session("new"), Source::Cli, |tx, ctx| ops::decide::answer(tx, ctx, &late, "Drop"));
    assert!(answers.is_err(), "nor does it answer for the owner");
    answer(&mut env, &late, "Drop");
    assert_eq!(news(&mut env, "new"), vec![early.clone(), late.clone()]);
    let seqs: Vec<i64> =
        env.as_(&session("new"), |tx, ctx| ops::inbox::list(tx, ctx, "new")).iter().map(|i| i.seq).collect();
    env.as_(&session("new"), |tx, ctx| ops::inbox::ack(tx, ctx, "new", &seqs));
    assert_eq!(waiting(&mut env), Vec::<String>::new(), "read");
    env.as_(&session("new"), |tx, ctx| ops::decide::done(tx, ctx, &early));
    env.as_(&session("new"), |tx, ctx| msg::ack(tx, ctx, "new", &got));
    // Its own restart in turn gets what comes later for either of them.
    let after = say(&mut env, "peer", "Haru", "one more");
    end(&mut env, "new");
    begin(&mut env, "third", "Umi", "/work/app", 4);
    assert_eq!(unread(&mut env, "third"), vec![after]);
}

/// Another folder gets nothing for an hour, then the owner's answers only. The mail still waits for the folder.
#[test]
fn elsewhere_only_the_answers_go_and_only_after_an_hour() {
    let mut env = Env::new("quiet-elsewhere");
    let (left, early, late) = ended_with_open_ends(&mut env);
    begin(&mut env, "soon", "Sora", "/work/third", 3);
    env.as_(&session("soon"), |tx, ctx| ops::inbox::adopt(tx, ctx, "soon"));
    assert_eq!((news(&mut env, "soon"), unread(&mut env, "soon")), (vec![], vec![]));
    let row = env.db_read(|r| ops::decide::answered_row(r, "owner", ops::need_decision(r, &early)?));
    assert!(row.answered_words.ends_with(ops::decide::NOT_PICKED_UP), "{}", row.answered_words);
    env.advance(60);
    assert_eq!(waiting(&mut env), vec![early.clone()], "nobody has read it");
    begin(&mut env, "later", "Umi", "/work/third", 4);
    assert_eq!(news(&mut env, "later"), vec![early]);
    assert_eq!(unread(&mut env, "later"), Vec::<String>::new(), "never the mail");
    assert!(!may_drop(&mut env, "later", &late));
    begin(&mut env, "back", "Mio", "/work/app", 5);
    assert_eq!(unread(&mut env, "back"), vec![left]);
}

/// A pid given to a later process is another process.
#[test]
fn a_reused_pid_is_another_session() {
    let mut env = Env::new("quiet-pid");
    ended_with_open_ends(&mut env);
    begin_as(&mut env, "new", "Sora", "/work/third", &Process { started_at: Some(9_000_000), ..process(2) });
    assert_eq!(env.db_read(|r| r.session("new")).unwrap().name.as_deref(), Some("Sora"));
    assert_eq!((news(&mut env, "new"), unread(&mut env, "new")), (vec![], vec![]));
}

/// Taking an ended session's name passes on nothing: no mail, no answer, no say over its questions.
#[test]
fn an_ended_sessions_name_carries_nothing() {
    let mut env = Env::new("quiet-name");
    let (_, early, late) = ended_with_open_ends(&mut env);
    say(&mut env, "peer", "Haru", "sent while Haru was gone");
    begin(&mut env, "new", "Haru", "/work/third", 3);
    assert_eq!((news(&mut env, "new"), unread(&mut env, "new")), (vec![], vec![]));
    assert!(!may_drop(&mut env, "new", &late));
    assert_eq!(waiting(&mut env), vec![early]);
    let fresh = say(&mut env, "peer", "Haru", "for the Haru here now");
    assert_eq!(unread(&mut env, "new"), vec![fresh]);
}

/// A live session keeps its mail and answers, whoever starts in its folder, shares its process or takes its name, and
/// however long it is silent.
#[test]
fn a_live_sessions_mail_never_moves() {
    let mut env = Env::new("quiet-live");
    begin(&mut env, "peer", "Kaze", "/work/other", 1);
    begin(&mut env, "first", "Haru", "/work/app", 2);
    let before = say(&mut env, "peer", "Haru", "for the first Haru");
    let early = ask(&mut env, "first", PRICING);
    answer(&mut env, &early, "Keep");
    env.advance(3 * 24 * 60);
    begin(&mut env, "second", "Haru", "/work/app", 2);
    env.as_(&session("second"), |tx, ctx| ops::inbox::adopt(tx, ctx, "second"));
    assert_eq!((news(&mut env, "second"), unread(&mut env, "second")), (vec![], vec![]));
    assert_eq!((news(&mut env, "first"), unread(&mut env, "first")), (vec![early], vec![before]));
}

/// A name nobody has had takes no mail: the sender hears at once.
#[test]
fn a_message_to_a_name_nobody_has_is_refused() {
    let mut env = Env::new("quiet-unknown");
    named(&mut env, "s1", "Haru");
    let err = env.try_as(&session("s1"), Source::Cli, |tx, ctx| msg::send(tx, ctx, "Hikari", "hi")).unwrap_err();
    assert!(err.message.contains("no session is called") && err.message.contains("Haru"), "{}", err.message);
}

/// What a full brief leaves out comes in the next ones: an answer and a stage move are each shown once.
#[test]
fn what_a_brief_cuts_comes_in_the_next() {
    let mut env = Env::new("quiet-cut");
    named(&mut env, "s1", "Haru");
    let mut want = Vec::new();
    for i in 0..5 {
        let w = env.work(&format!("Part {i}"));
        env.builder("s1", &w).ok();
        want.push(w);
        let d = ask(&mut env, "s1", &format!("Which of the {i} tables on page {i} stays?"));
        answer(&mut env, &d, "Keep");
        want.push(d);
    }
    let mut shown = Vec::new();
    for _ in 0..4 {
        let text = env.as_(&session("s1"), |tx, ctx| {
            let b = briefing::brief(tx, ctx, None, true)?;
            let lines = briefing::lines(&*tx, &b, ctx.now, None)?;
            briefing::ack_shown(tx, ctx, &b, &lines)?;
            Ok(briefing::text(&lines))
        });
        shown.push(text);
    }
    for id in want.iter().filter(|id| id.starts_with("D-")) {
        let told = shown.iter().filter(|t| t.contains(&format!("The owner answered {id} "))).count();
        assert_eq!(told, 1, "{id} in\n{}", shown.join("\n---\n"));
    }
    for id in want.iter().filter(|id| !id.starts_with("D-")) {
        let moved = shown.iter().flat_map(|t| t.lines()).filter(|l| l.contains(&format!("{id} ")) && l.contains(" → "));
        assert!(moved.count() <= 1, "{id} moves once in\n{}", shown.join("\n---\n"));
    }
}

/// A subagent's question is on Needs you by itself, for its session too, with nobody lifting it.
#[test]
fn a_subagents_question_reaches_needs_you_by_itself() {
    let mut env = Env::new("quiet-subagent");
    named(&mut env, "s1", "Haru");
    let w = env.work("Pricing page");
    env.subagent("s1", "ag-11bb22cc", &w);
    let input = decision(PRICING);
    let id = env.as_(&agent("s1", "ag-11bb22cc"), |tx, ctx| ops::decide::ask(tx, ctx, &input)).id;
    let rows = env.as_(&session("s1"), |tx, ctx| {
        let all = ops::needs_you::list(&*tx, ctx.cfg, ctx.now)?;
        assert!(all.flat().any(|r| r.id == id), "the owner's list");
        ops::needs_you::for_session(&*tx, ctx.now, "s1", all)
    });
    assert!(rows.flat().any(|r| r.id == id), "its session's own rows");
}

/// Only a message that asks for something, answers something or comes from the owner starts a turn.
#[test]
fn a_message_that_needs_no_reply_starts_no_turn() {
    let mut env = Env::new("quiet-wake");
    named(&mut env, "s1", "Haru");
    named(&mut env, "s2", "Kaze");
    let post = |env: &mut Env, who: &str, p: Post| env.as_(&session(who), |tx, ctx| msg::post(tx, ctx, &p)).id;
    let to =
        |to: &str, kind: Kind, text: &str| Post { kind, to: Some(to.into()), text: text.into(), ..Default::default() };
    let quiet = |env: &mut Env, sid: &str, id: &str| {
        let items = env.as_(&session(sid), |tx, ctx| ops::inbox::list(tx, ctx, sid));
        items.into_iter().find(|i| i.data["msg"] == id).unwrap_or_else(|| panic!("no {id}")).quiet
    };
    let fyi = post(&mut env, "s2", to("Haru", Kind::Fyi, "rebased"));
    let broadcast = post(&mut env, "s2", to("all", Kind::Fyi, "main is green"));
    let request = post(&mut env, "s2", to("Haru", Kind::Request, "which branch?"));
    assert!(quiet(&mut env, "s1", &fyi) && quiet(&mut env, "s1", &broadcast));
    assert!(!quiet(&mut env, "s1", &request), "a request wakes its receiver");
    let asked = post(&mut env, "s1", to("Kaze", Kind::Request, "ready to merge?"));
    let reply = Post { kind: Kind::Reply, reply_to: Some(asked), text: "yes".into(), ..Default::default() };
    let reply = post(&mut env, "s2", reply);
    assert!(!quiet(&mut env, "s1", &reply), "the answer to a question wakes its asker");
    let owner = env.as_(&human(), |tx, ctx| msg::send(tx, ctx, "Haru", "stop the deploy")).id;
    assert!(!quiet(&mut env, "s1", &owner), "the owner's words always do");
    let notice = |env: &mut Env, needs: Needs| {
        env.as_(&session("s2"), |tx, ctx| msg::notice(tx, ctx, "Haru", format!("{needs:?}"), None, needs)).id
    };
    let (act, news) = (notice(&mut env, Needs::Action), notice(&mut env, Needs::Nothing));
    assert!(!quiet(&mut env, "s1", &act) && quiet(&mut env, "s1", &news), "loom's notice wakes when it needs action");
    let owes = env.as_(&session("s1"), |tx, ctx| ops::request::inbox(&*tx, ctx)).owes;
    assert_eq!(owes.into_iter().map(|q| q.id).collect::<Vec<_>>(), vec![request], "only the request is owed");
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
    fn new(name: &str) -> Bin {
        let dir = temp_dir(name);
        let cfg = TEST_CONFIG.replace("ancestors = [\"claude\"]", "ancestors = [\"loom-test-claude\"]");
        std::fs::write(dir.join("loom.toml"), cfg).unwrap();
        drop(loom::store::Db::open(&dir.join("data/loom.db")).unwrap());
        Bin { dir }
    }

    fn cmd(&self, args: &[&str], sid: Option<&str>) -> Command {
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
        if let Some(sid) = sid {
            c.env("CLAUDE_CODE_SESSION_ID", sid);
        }
        stand_in::apply(&mut c, &self.dir);
        c
    }

    fn json(&self, args: &[&str], sid: Option<&str>) -> Value {
        let out = self.cmd(&[&["--json"], args].concat(), sid).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn hook(&self, name: &str, input: Value) -> Value {
        use std::io::Write;
        let mut child = self.cmd(&["hook", name], None).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
        let text = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
        if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap() }
    }

    fn start(&self, sid: &str) {
        self.hook(
            "session-start",
            json!({"session_id": sid, "cwd": self.dir, "source": "startup", "hook_event_name": "SessionStart"}),
        );
    }

    fn prompt(&self, sid: &str, text: &str) -> String {
        let out = self.hook(
            "context",
            json!({"session_id": sid, "cwd": self.dir, "prompt": text, "hook_event_name": "UserPromptSubmit"}),
        );
        out.pointer("/hookSpecificOutput/additionalContext").and_then(Value::as_str).unwrap_or_default().to_string()
    }
}

/// One prompt carries a few KB of messages; the rest are listed by id and first line and stay unread.
#[test]
fn a_prompt_caps_its_messages_and_loses_none() {
    let b = Bin::new("quiet-cap");
    b.start("s1");
    b.start("s2");
    b.json(&["session", "name", "Haru"], Some("s1"));
    let ids: Vec<String> = (0..30)
        .map(|i| {
            let text = format!("first line {i}\n{}", "what changed and why it matters ".repeat(30));
            b.json(&["room", "say", "--to", "Haru", &text], Some("s2"))["id"].as_str().unwrap().to_string()
        })
        .collect();
    let first = b.prompt("s1", "go on");
    assert!(first.len() <= 6 * 1024, "{} bytes", first.len());
    assert!(first.contains(&ids[0]) && first.contains("still unread (`loom room read`"), "{first}");
    assert!(first.contains(&format!("{} fyi", ids[8])) && first.contains("first line 8"), "{first}");
    let read = || b.json(&["room", "read"], Some("s1")).as_array().unwrap().clone();
    let left: Vec<Value> = [read(), read()].concat();
    let left: Vec<&str> = left.iter().filter_map(|m| m["id"].as_str()).collect();
    assert!(left.len() < 30 && left.contains(&ids[29].as_str()), "the rest was still unread: {left:?}");
    assert!(ids.iter().all(|id| left.contains(&id.as_str()) || first.contains(id.as_str())), "none is lost");
}

/// A question box goes to the owner's list and the agent carries on: refused at once, recorded, no mistake noted.
#[test]
fn a_question_box_becomes_an_owner_item_and_does_not_hold_the_turn() {
    let b = Bin::new("quiet-ask");
    b.start("s1");
    let question = "The build cache on this laptop holds 9 GB and the disk has 9 GB free, so the next large build may \
                    fail before it ends. Should the cache be cleaned now, before the release build starts?";
    let questions = json!([{"question": question, "header": "Disk", "options": [
        {"label": "Clean", "description": "frees 9 GB; the next build takes 4 minutes longer"},
        {"label": "Leave", "description": "nothing changes; the disk stays at 9 GB free"}]}]);
    let call = |event: &str, error: Value| {
        json!({"session_id": "s1", "cwd": b.dir, "hook_event_name": event, "tool_name": "AskUserQuestion",
               "tool_use_id": "t1", "tool_input": {"questions": questions}, "error": error})
    };
    let out = b.hook("pre-ask", call("PreToolUse", Value::Null));
    let out = &out["hookSpecificOutput"];
    assert_eq!(out["permissionDecision"], "deny", "{out}");
    let why = out["permissionDecisionReason"].as_str().unwrap();
    assert!(why.contains("D-1 on Needs you") && why.contains("carry on with the rest"), "{why}");
    b.hook("post-tool", call("PostToolUseFailure", json!(format!("PreToolUse hook denied the call: {why}"))));
    let mistakes = b.json(&["db", "query", "select count(*) as n from mistake"], None);
    assert_eq!(mistakes["rows"][0]["n"], 0, "{mistakes}");
    let open = b.json(&["db", "query", "select state from decision where id = 'D-1'"], None);
    assert_eq!(open["rows"][0]["state"], "open", "the owner still sees it: {open}");
}

/// A prompt that asks for big work gets no hint, and a prompt with nothing new gets nothing.
#[test]
fn an_ordinary_prompt_adds_nothing() {
    let b = Bin::new("quiet-prompt");
    b.start("s1");
    assert_eq!(b.prompt("s1", "plan this out before anyone starts: teams, shared billing, roles and invites"), "");
    assert_eq!(b.prompt("s1", "go on"), "");
}
