//! loom speaks only on a change or a block: the size of what it puts in an agent's context, what a restarted session
//! gets, which messages start a turn, and how an owner question goes out and its answer comes back.

mod common;

use std::path::PathBuf;
use std::process::{Command, Stdio};

use loom::domain::input::DecisionAsk;
use loom::domain::model::{ClaimHow, ClaimKind, DecisionKind};
use loom::domain::ops::msg::{self, Kind, Post};
use loom::domain::ops::{self, briefing};
use serde_json::{Value, json};

use common::{Env, T0, human, session, stand_in, temp_dir};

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

fn ask(env: &mut Env, sid: &str, what: &str) -> String {
    let ask = DecisionAsk {
        kind: DecisionKind::Decision,
        what: what.into(),
        ask: format!("{what} Say which."),
        unblocks: "the pricing page".into(),
        options: vec!["Keep".into(), "Drop".into()],
        gate_for: None,
        work_id: None,
    };
    env.as_(&session(sid), |tx, ctx| ops::decide::ask(tx, ctx, &ask)).id
}

/// The decisions whose answer waits for `sid`.
fn news(env: &mut Env, sid: &str) -> Vec<String> {
    let items = env.as_(&session(sid), |tx, ctx| ops::inbox::list(tx, ctx, sid));
    items.into_iter().filter(|i| i.kind == "decision.answered").filter_map(|i| i.decision_id).collect()
}

/// The always-on policy stays short and names everything only the owner decides.
#[test]
fn the_policy_is_short_and_keeps_every_owner_check() {
    assert!(POLICY.len() <= 1700, "{} bytes", POLICY.len());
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

/// A restarted session (new id, same name) gets what the old one left unread, never what it read.
#[test]
fn a_restarted_session_gets_only_what_was_left_unread() {
    let mut env = Env::new("quiet-restart");
    named(&mut env, "peer", "Kaze");
    named(&mut env, "old", "Haru");
    let handled: Vec<String> = (0..60).map(|i| say(&mut env, "peer", "Haru", &format!("handled {i}"))).collect();
    env.as_(&session("old"), |tx, ctx| msg::ack(tx, ctx, "old", &handled));
    let left = say(&mut env, "peer", "Haru", "left unread");
    end(&mut env, "old");
    let held = say(&mut env, "peer", "Haru", "sent while nobody was Haru");
    named(&mut env, "new", "Haru");
    let mut got = unread(&mut env, "new");
    got.sort();
    let mut want = vec![left, held];
    want.sort();
    assert_eq!(got, want);
}

/// Taking a live session's name brings none of its messages, old or new.
#[test]
fn a_name_taken_twice_never_shares_a_live_sessions_messages() {
    let mut env = Env::new("quiet-live-name");
    named(&mut env, "peer", "Kaze");
    named(&mut env, "first", "Haru");
    let before = say(&mut env, "peer", "Haru", "for the first Haru");
    env.advance(1);
    named(&mut env, "second", "Haru");
    let after = say(&mut env, "peer", "Haru", "still for the first Haru");
    assert_eq!(unread(&mut env, "second"), Vec::<String>::new());
    assert_eq!(unread(&mut env, "first"), vec![before, after]);
}

/// The owner's answer reaches the session that asked, also when it restarted before or after the answer.
#[test]
fn an_answer_reaches_the_session_that_asked_after_a_restart() {
    let mut env = Env::new("quiet-answer");
    named(&mut env, "old", "Haru");
    let early = ask(&mut env, "old", "Which pricing table stays?");
    let late = ask(&mut env, "old", "Which footer links go on the help page?");
    end(&mut env, "old");
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &early, "Keep"));
    named(&mut env, "other", "Kaze");
    env.as_(&session("other"), |tx, ctx| ops::inbox::adopt(tx, ctx, "other"));
    assert_eq!(news(&mut env, "other"), Vec::<String>::new(), "it waits for its asker");
    named(&mut env, "new", "Haru");
    assert_eq!(news(&mut env, "new"), vec![early.clone()]);
    let b = env.as_(&session("new"), |tx, ctx| briefing::brief(tx, ctx, None, false));
    assert!(b.text.contains(&late), "its open question shows in the brief: {}", b.text);
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &late, "Drop"));
    assert_eq!(news(&mut env, "new"), vec![early, late]);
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
    let alert = post(&mut env, "s2", Post { wakes: true, ..to("Haru", Kind::Fyi, "your builder stalled") });
    assert!(!quiet(&mut env, "s1", &alert));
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
