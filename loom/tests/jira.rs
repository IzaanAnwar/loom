//! The Jira sync through the real binary and a fake `acli` on PATH (`fixtures/jira/fake-acli.py`, one
//! project in a JSON file). Nothing here reaches a real Jira. Time comes from LOOM_NOW.
#![cfg(unix)] // a fake `acli` symlinked onto PATH

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

use common::{T0, stand_in, temp_dir};
use loom::store::{Db, Store};

const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");
const FAKE_AGENT: &str = "loom-test-claude";
const SECRET: &str = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";
const SITE: &str = "acme.example.net";

struct Jira {
    dir: PathBuf,
}

impl Drop for Jira {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Jira {
    fn new(name: &str) -> Jira {
        let j = Jira { dir: temp_dir(name) };
        let cfg = TEST_CONFIG
            .replace("ancestors = [\"claude\"]", &format!("ancestors = [\"{FAKE_AGENT}\"]"))
            .replace("site = \"\"\nproject = \"\"", &format!("site = \"{SITE}\"\nproject = \"ENG\""))
            .replace("type = \"Task\"", "type = \"Story\"")
            .replace("skip_repos = []", "skip_repos = [\"engineering\"]")
            .replace("ignore_labels = []", "ignore_labels = [\"pre-loom-backlog\"]")
            .replace("cancelled = \"\"", "cancelled = \"DROPPED\"")
            .replace("[jira.accounts]\n", "[jira.accounts]\nowner = \"acc-owner\"\nana = \"acc-ana\"\n");
        std::fs::write(j.dir.join("loom.toml"), cfg).unwrap();
        let bin = j.dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/jira/fake-acli.py");
        std::os::unix::fs::symlink(fake, bin.join("acli")).unwrap();
        j.set_state(json!({"site": SITE, "issues": {}}));
        j
    }

    fn state(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.dir.join("state.json")).unwrap()).unwrap()
    }

    fn set_state(&self, v: Value) {
        std::fs::write(self.dir.join("state.json"), v.to_string()).unwrap();
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("acli.log")).unwrap_or_default()
    }

    fn writes(&self) -> Vec<Value> {
        self.log()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|c| ["create", "edit", "transition"].contains(&c["argv"][2].as_str().unwrap_or_default()))
            .collect()
    }

    /// The writes to a card's status or summary (loom's own block and labels left out).
    fn overwrites(&self) -> usize {
        self.writes()
            .iter()
            .filter(|c| {
                c["argv"][2] == "transition"
                    || serde_json::from_str::<Value>(c["stdin"].as_str().unwrap_or("{}"))
                        .is_ok_and(|b| c["argv"][2] == "edit" && b.get("summary").is_some())
            })
            .count()
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let path = format!("{}:{}", self.dir.join("bin").display(), stand_in::path(&self.dir));
        let mut c = Command::new(env!("CARGO_BIN_EXE_loom"));
        c.args(args)
            .env("LOOM_DB", self.dir.join("loom.db"))
            .env("LOOM_NOW", T0)
            .env("LOOM_CONFIG", self.dir.join("loom.toml"))
            .env("PATH", path)
            .env("FAKE_ACLI_STATE", self.dir.join("state.json"))
            .env("FAKE_ACLI_LOG", self.dir.join("acli.log"))
            .env_remove("LOOM_SESSION")
            .env_remove("LOOM_AGENT")
            .env_remove("LOOM_RUN")
            .env_remove("LOOM_ACTOR")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CLAUDECODE")
            .env_remove("CODEX_THREAD_ID");
        stand_in::apply(&mut c, &self.dir);
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> Value {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let out = self.run(&all);
        assert!(
            out.status.success(),
            "{args:?}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn start_session(&self, id: &str, name: &str) {
        let mut start =
            self.cmd(&["hook", "session-start"]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
        let input = json!({"session_id": id, "cwd": "/w", "source": "startup", "hook_event_name": "SessionStart"});
        std::io::Write::write_all(&mut start.stdin.take().unwrap(), input.to_string().as_bytes()).unwrap();
        assert!(start.wait().unwrap().success());
        assert!(self.cmd(&["session", "name", name]).env("LOOM_SESSION", id).output().unwrap().status.success());
    }

    fn work(&self, title: &str, extra: &[&str]) -> String {
        let mut args = vec!["work", "new", title, "--repo", "acme-app", "--type", "feature", "--horizon", "now"];
        args.extend_from_slice(extra);
        self.ok(&args)["work"]["id"].as_str().unwrap().to_string()
    }
}

/// Checkpoint 1 and 2: the dry run lists the parents it would create and writes nothing; the live sync creates them
/// with status, labels and assignee; a rerun changes nothing; a planted secret never reaches acli.
#[test]
fn parents_go_to_jira_once_and_a_planted_secret_never_does() {
    let j = Jira::new("jira-parents");
    let parent =
        j.work(&format!("Customers see what needs them first {SECRET}"), &["--accountable", "owner", "--area", "ui"]);
    j.work("One child", &["--parent", &parent]);
    let lone = j.work("A single item nobody marked", &[]);
    let bug = j.work("A bug with a child", &[]);
    j.ok(&["work", "edit", &bug, "--type", "bug"]);
    j.work("Its child", &["--parent", &bug]);
    let tooling =
        j.ok(&["work", "new", "Tooling epic", "--repo", "acme-engineering", "--type", "feature", "--horizon", "now"]);
    let tooling = tooling["work"]["id"].as_str().unwrap().to_string();
    j.work("Tooling child", &["--parent", &tooling]);

    let plan = j.ok(&["sync", "jira", "--dry-run"]);
    let lines: Vec<&str> = plan["actions"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect();
    assert_eq!(lines.len(), 1, "only the parent; never a bug, a skipped repo or an unmarked single item: {lines:?}");
    assert!(lines[0].starts_with(&format!("create   {parent}: Story")), "{lines:?}");
    assert!(!lines[0].contains(SECRET) && !lines.join(" ").contains(&lone));
    assert!(j.writes().is_empty(), "a dry run writes nothing to Jira");
    assert!(j.state()["issues"].as_object().unwrap().is_empty());

    let first = j.ok(&["sync", "jira"]);
    assert!(first["writes"].as_bool().unwrap(), "the owner's sync writes");
    let issue = j.state()["issues"]["ENG-1"].clone();
    assert_eq!(issue["status"], "To Do", "planned maps to the built-in To Do");
    assert_eq!(issue["assignee"], "acc-owner");
    let labels: Vec<&str> = issue["labels"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect();
    for want in ["app", "ui"] {
        assert!(labels.contains(&want), "{want} in {labels:?}");
    }
    for gone in ["loom", "loom-board-owner", parent.as_str()] {
        assert!(!labels.contains(&gone), "ITEM-507: no tool labels on a card: {labels:?}");
    }
    assert!(issue["summary"].as_str().unwrap().starts_with("Customers see what needs them first"));
    assert!(!j.log().contains(SECRET), "the secret never reached acli: {}", j.log());

    let calls = j.writes().len();
    let again = j.ok(&["sync", "jira"]);
    assert!(again["actions"].as_array().unwrap().is_empty(), "a rerun writes nothing: {again}");
    assert_eq!(j.writes().len(), calls);
    assert_eq!(j.state()["issues"].as_object().unwrap().len(), 1, "no duplicate");
    assert_eq!(again["unchanged"], json!([parent]));
}

/// `work new --jira` creates the item, marks it and syncs in one step; a bug, or a parent that is no Jira key, is
/// refused before anything is made.
#[test]
fn work_new_with_jira_gets_its_card_in_one_step() {
    let j = Jira::new("jira-new");
    let made = j.ok(&[
        "work", "new", "Customers export their invoices", "--repo", "acme-app", "--type", "feature", "--horizon", "now",
        "--jira", "--jira-parent", "ENG-9",
    ]);
    let id = made["work"]["id"].as_str().unwrap().to_string();
    let issues = j.state()["issues"].clone();
    let card = issues.as_object().unwrap().values().find(|i| i["summary"] == "Customers export their invoices");
    assert!(card.is_some(), "the card exists after the one command: {issues}");
    let again = j.ok(&["sync", "jira", "--dry-run"]);
    assert!(!again.to_string().contains(&format!("create   {id}")), "nothing left to create: {again}");
    let bug = j.run(&["work", "new", "A crash", "--repo", "acme-app", "--type", "bug", "--jira"]);
    assert_eq!(bug.status.code(), Some(2));
    assert!(j.ok(&["work", "find", "A crash"]).as_array().unwrap().is_empty(), "nothing was created");
    let bad = j.run(&["work", "new", "Quarterly tax reminders", "--repo", "acme-app", "--type", "feature", "--jira",
                      "--jira-parent", "not a key"]);
    assert_eq!(bad.status.code(), Some(2), "{}", String::from_utf8_lossy(&bad.stderr));
    assert!(j.ok(&["work", "find", "Quarterly tax reminders"]).as_array().unwrap().is_empty(), "nothing was created");
}

/// A person's status and summary change in Jira is respected: nothing is written back, the item adopts the
/// summary as its title, its stage stays, the session holding it hears once, and the item shows Jira's status. loom's
/// own next change is written.
#[test]
fn a_hand_edit_in_jira_is_respected_and_never_moves_loom() {
    let j = Jira::new("jira-hand-edit");
    let parent = j.work("Outcome title", &[]);
    j.work("child", &["--parent", &parent]);
    j.ok(&["sync", "jira"]);
    j.start_session("s-1", "acme-a0");
    assert!(
        j.cmd(&["session", "claim", "work", &parent]).env("LOOM_SESSION", "s-1").output().unwrap().status.success()
    );
    let mut s = j.state();
    s["issues"]["ENG-1"]["status"] = "Done".into();
    s["issues"]["ENG-1"]["summary"] = "renamed by hand".into();
    s["issues"]["ENG-1"]["labels"].as_array_mut().unwrap().push("P1".into());
    j.set_state(s);
    let stage_before = j.ok(&["work", "show", &parent])["work"]["stage"].clone();
    let calls = j.overwrites();
    let back = j.ok(&["sync", "jira"]);
    assert_eq!(j.overwrites(), calls, "nothing written back: {back}");
    let lines = back["actions"].to_string();
    assert!(lines.contains("respect") && lines.contains("Done"), "{lines}");
    let i = j.state()["issues"]["ENG-1"].clone();
    assert_eq!((i["status"].as_str(), i["summary"].as_str()), (Some("Done"), Some("renamed by hand")));
    let w = j.ok(&["work", "show", &parent])["work"].clone();
    assert_eq!(w["title"], "renamed by hand", "the item adopts the summary set in Jira");
    assert_eq!(w["stage"], stage_before, "Jira never sets a loom stage");
    let differs = j.ok(&["work", "show", &parent, "--full"])["facts"]["jira"]["differs"].to_string();
    assert!(differs.contains("status \\\"Done\\\", set in Jira"), "{differs}");
    let mut db = Db::open(&j.dir.join("loom.db")).unwrap();
    let told = |db: &mut Db| db.read(|r| loom::domain::ops::msg::list(r, T0.parse().unwrap(), "s-1", true)).unwrap();
    let inbox = told(&mut db);
    assert_eq!(inbox.len(), 1, "{inbox:?}");
    assert!(inbox[0].text.contains("ENG-1 was moved to Done in Jira"), "{}", inbox[0].text);

    let again = j.ok(&["sync", "jira"]);
    assert_eq!(j.overwrites(), calls, "the ITEM-693 ping-pong is gone: {again}");
    assert_eq!(told(&mut db).len(), 1, "told once");

    j.ok(&["work", "cancel", &parent, "--reason", "dropped by the owner"]);
    j.ok(&["sync", "jira"]);
    assert_eq!(j.state()["issues"]["ENG-1"]["status"], "DROPPED", "loom's own change is written");
    assert!(j.ok(&["work", "show", &parent, "--full"])["facts"]["jira"]["differs"].is_null());
}

/// Both sides changed: nothing is written and the owner is asked once (nobody holds the item); "Put loom's
/// back" has the next sync write loom's status. A summary both changed, kept as Jira's, becomes the item's title.
#[test]
fn both_sides_changed_is_asked_once_and_the_answer_is_applied() {
    let j = Jira::new("jira-conflict");
    let parent = j.work("Outcome title", &[]);
    j.work("child", &["--parent", &parent]);
    j.ok(&["sync", "jira"]);
    let mut s = j.state();
    s["issues"]["ENG-1"]["status"] = "Done".into();
    s["issues"]["ENG-1"]["summary"] = "Their name for it".into();
    j.set_state(s);
    j.ok(&["work", "cancel", &parent, "--reason", "dropped by the owner"]);
    j.ok(&["work", "edit", &parent, "--title", "Our new name"]);
    let calls = j.overwrites();
    let out = j.ok(&["sync", "jira"]);
    assert_eq!(j.overwrites(), calls, "nothing written: {out}");
    assert!(out["actions"].to_string().contains("conflict"), "{out}");
    let open = |j: &Jira| {
        Db::open(&j.dir.join("loom.db"))
            .unwrap()
            .read(|r| {
                let q = loom::store::DecisionQuery {
                    states: vec![loom::domain::model::DecisionState::Open],
                    work_id: Some(parent.clone()),
                    ..Default::default()
                };
                r.decisions(&q)
            })
            .unwrap()
    };
    let asked = open(&j);
    assert_eq!(asked.len(), 2, "one question per field: {asked:?}");
    assert!(asked.iter().all(|d| d.options == ["Keep Jira", "Put loom's back"]));
    let differs = j.ok(&["work", "show", &parent, "--full"])["facts"]["jira"]["differs"].to_string();
    assert!(differs.contains("both changed"), "{differs}");
    j.ok(&["sync", "jira"]);
    assert_eq!(open(&j).len(), 2, "asked once");
    assert_eq!(j.overwrites(), calls);

    let status_q = asked.iter().find(|d| d.what.contains("status")).unwrap();
    j.ok(&["decide", "answer", &status_q.id, "Put loom's back"]);
    j.ok(&["sync", "jira"]);
    j.ok(&["sync", "jira"]);
    assert_eq!(j.state()["issues"]["ENG-1"]["status"], "DROPPED", "loom's status is put back");
    let kept = j.ok(&["work", "jira", "keep", &parent, "--jira"]);
    assert!(kept["kept"].to_string().contains("keeps Jira's"), "{kept}");
    assert_eq!(j.ok(&["work", "show", &parent])["work"]["title"], "Their name for it");
    assert!(open(&j).is_empty(), "the summary's question is settled with it");
    let before = j.overwrites();
    j.ok(&["sync", "jira"]);
    assert_eq!(j.overwrites(), before, "Jira's summary stays");
    assert_eq!(j.state()["issues"]["ENG-1"]["summary"], "Their name for it");
}

/// An item linked to an existing issue keeps that issue's summary, assignee and description; loom adds its labels
/// and block and sets the status. Linking is the owner's.
#[test]
fn a_linked_issue_keeps_what_is_its_own() {
    let j = Jira::new("jira-link");
    let theirs = json!({"type": "doc", "version": 1, "content": [
        {"type": "paragraph", "content": [{"type": "text", "text": "Their plan"}]}]});
    j.set_state(json!({"site": SITE, "next": 60, "issues": {"ENG-53": {
        "key": "ENG-53", "summary": "Their ticket", "type": "Story", "status": "In Progress", "labels": ["P1"],
        "assignee": "acc-ana", "description": theirs}}}));
    let item = j.work("Hosted mailboxes", &[]);
    j.ok(&["work", "jira", "mark", &item]);
    j.ok(&["work", "jira", "link", &item, "eng-53"]);
    let out = j.ok(&["sync", "jira"]);
    assert!(out["actions"].as_array().unwrap().iter().all(|a| !a.as_str().unwrap().starts_with("create")), "{out}");
    let i = j.state()["issues"]["ENG-53"].clone();
    assert_eq!((i["summary"].as_str(), i["assignee"].as_str()), (Some("Their ticket"), Some("acc-ana")));
    assert_eq!(i["description"]["content"][0]["content"][0]["text"], "Their plan");
    let block: Vec<String> = i["description"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["content"][0]["text"].as_str().map(str::to_string))
        .collect();
    assert!(block.iter().any(|l| l.starts_with(&format!("— loom: {item}"))), "{block:?}");
    assert!(!i["labels"].as_array().unwrap().contains(&json!(item)), "ITEM-507: the block, not a label, marks it");
    assert!(i["labels"].as_array().unwrap().contains(&json!("P1")), "their label stays");
    assert_eq!(j.ok(&["sync", "jira"])["actions"], json!([]), "linked and in step: nothing more");
    // Their status is the baseline, and linking again doesn't reset it.
    assert_eq!(i["status"], "In Progress", "loom's To Do never overwrites the status they set");
    j.ok(&["work", "jira", "link", &item, "ENG-53"]);
    j.ok(&["sync", "jira"]);
    assert_eq!(j.state()["issues"]["ENG-53"]["status"], "In Progress");
    assert_eq!(j.overwrites(), 0, "{:?}", j.writes());
}

/// A card shows a title cut at its first clause; a typo fixed in that summary in Jira is respected but never
/// replaces the longer title (nor bakes the cut into it).
#[test]
fn a_summary_edit_never_cuts_a_longer_title() {
    let j = Jira::new("jira-long-title");
    let parent = j.work("Fix login; handle SSO and MFA for tenants", &[]);
    j.work("child", &["--parent", &parent]);
    j.ok(&["sync", "jira"]);
    assert_eq!(j.state()["issues"]["ENG-1"]["summary"], "Fix login…");
    let mut s = j.state();
    s["issues"]["ENG-1"]["summary"] = "Fix log-in…".into();
    j.set_state(s);
    let calls = j.overwrites();
    j.ok(&["sync", "jira"]);
    j.ok(&["sync", "jira"]);
    assert_eq!(j.overwrites(), calls, "their summary is not written back");
    assert_eq!(j.ok(&["work", "show", &parent])["work"]["title"], "Fix login; handle SSO and MFA for tenants");
    let differs = j.ok(&["work", "show", &parent, "--full"])["facts"]["jira"]["differs"].to_string();
    assert!(differs.contains("summary") && differs.contains("Fix log-in"), "{differs}");
}

/// A conflict that clears by itself (Jira moved back to loom's value) closes the owner's open question.
#[test]
fn a_conflict_that_clears_itself_closes_its_question() {
    let j = Jira::new("jira-conflict-clears");
    let parent = j.work("Outcome title", &[]);
    j.work("child", &["--parent", &parent]);
    j.ok(&["sync", "jira"]);
    let mut s = j.state();
    s["issues"]["ENG-1"]["status"] = "Done".into();
    j.set_state(s);
    j.ok(&["work", "cancel", &parent, "--reason", "dropped by the owner"]);
    j.ok(&["sync", "jira"]);
    let decisions = |j: &Jira| {
        Db::open(&j.dir.join("loom.db"))
            .unwrap()
            .read(|r| r.decisions(&loom::store::DecisionQuery { work_id: Some(parent.clone()), ..Default::default() }))
            .unwrap()
    };
    let asked = decisions(&j);
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0].state, loom::domain::model::DecisionState::Open);
    let mut s = j.state();
    s["issues"]["ENG-1"]["status"] = "DROPPED".into();
    j.set_state(s);
    j.ok(&["sync", "jira"]);
    assert_eq!(decisions(&j)[0].state, loom::domain::model::DecisionState::Dropped, "closed: nothing to answer");
    assert!(j.ok(&["work", "show", &parent, "--full"])["facts"]["jira"]["differs"].is_null());
}

/// The sync records against a plan read before acli ran. A note loom's side moved past meanwhile (a rename)
/// is skipped instead of overwriting the rename, and a conflict another sync already asked about is not asked twice.
#[test]
fn a_stale_note_is_skipped_and_a_conflict_is_asked_once() {
    use loom::jira::map::{self, Field};
    use loom::jira::respect::{self, Note, Verdict};
    let j = Jira::new("jira-stale-note");
    let parent = j.work("Outcome title", &[]);
    j.work("child", &["--parent", &parent]);
    j.ok(&["sync", "jira"]);
    j.ok(&["work", "edit", &parent, "--title", "Renamed in loom meanwhile"]);
    let cfg = loom::config::Config::parse(&std::fs::read_to_string(j.dir.join("loom.toml")).unwrap(), "t").unwrap();
    let ctx = loom::domain::ops::Ctx {
        cfg: &cfg,
        now: T0.parse().unwrap(),
        actor: loom::domain::ops::self_actor(&cfg),
        session_id: None,
        run_id: None,
        source: loom::domain::model::Source::Sync,
        grant: None,
        on_behalf_of: None,
    };
    let note = |field, loom: &str, jira: &str, verdict| Note {
        work_id: parent.clone(),
        key: "ENG-1".into(),
        field,
        loom: loom.into(),
        jira: jira.into(),
        verdict,
        stage: loom::domain::model::Stage::Planned,
        linked: false,
    };
    let mut db = Db::open(&j.dir.join("loom.db")).unwrap();
    let renamed = note(Field::Summary, "Outcome title", "Their name", Verdict::Respected);
    let line = db
        .write(|tx| {
            let sides = map::sides(&*tx)?;
            respect::record(tx, &ctx, &renamed, &sides)
        })
        .unwrap();
    assert_eq!(line, None, "loom renamed it since the plan: skipped");
    assert_eq!(j.ok(&["work", "show", &parent])["work"]["title"], "Renamed in loom meanwhile");

    let both = note(Field::Status, "In Review", "Done", Verdict::Conflict);
    for _ in 0..2 {
        db.write(|tx| {
            let sides = map::sides(&*tx)?;
            respect::record(tx, &ctx, &both, &sides)
        })
        .unwrap();
    }
    let open = db
        .read(|r| r.decisions(&loom::store::DecisionQuery { work_id: Some(parent.clone()), ..Default::default() }))
        .unwrap();
    assert_eq!(open.len(), 1, "one question per issue and field: {open:?}");
}

/// The project's issues this board doesn't own come back read-only; a signed-out acli is a loud, recorded failure
/// in the status line and the brief from the first failing sync.
#[test]
fn teammates_issues_come_back_and_a_signed_out_acli_shows_at_once() {
    let j = Jira::new("jira-readback");
    j.start_session("s-1", "acme-a0");
    let mention = json!({"type": "doc", "version": 1, "content": [{"type": "paragraph", "content": [
        {"type": "text", "text": "@acme-a0 the domains list is mine this week, ping me before you touch it"}]}]});
    j.set_state(json!({"site": SITE, "issues": {
        "ENG-7": {"key": "ENG-7", "summary": "Domains list rework", "type": "Story", "status": "In Progress",
                  "labels": ["app", "loom-board-ana"], "assignee": "acc-ana",
                  "comments": [{"id": "c-1", "author": {"accountId": "acc-ana", "displayName": "Ana"}, "body": mention}]},
        "ENG-8": {"key": "ENG-8", "summary": "Old and done", "type": "Story", "status": "Done", "labels": [],
                  "assignee": "acc-ana"}}}));
    j.ok(&["sync", "jira"]);
    let ext = Db::open(&j.dir.join("loom.db")).unwrap().read(|r| loom::jira::external(r)).unwrap();
    let seven = ext.iter().find(|e| e.key == "ENG-7").unwrap();
    assert_eq!((seven.person.as_deref(), seven.board.as_deref()), (Some("ana"), Some("ana")));
    assert_eq!(seven.repos, vec!["app".to_string()]);
    assert_eq!(seven.url, format!("https://{SITE}/browse/ENG-7"));
    assert!(!ext.iter().find(|e| e.key == "ENG-8").unwrap().open());
    assert!(j.ok(&["status"])["sync_stalled"].is_null(), "fresh");
    let mut db = Db::open(&j.dir.join("loom.db")).unwrap();
    let cfg = loom::config::Config::parse(&std::fs::read_to_string(j.dir.join("loom.toml")).unwrap(), "t").unwrap();
    let home = db
        .read(|r| {
            let ctx = loom::domain::ops::Ctx {
                cfg: &cfg,
                now: T0.parse().unwrap(),
                actor: loom::domain::ops::self_actor(&cfg),
                session_id: None,
                run_id: None,
                source: loom::domain::model::Source::Cli,
                grant: None,
                on_behalf_of: None,
            };
            loom::domain::ops::home::home(r, &ctx)
        })
        .unwrap();
    let ana = home.live.teammates.iter().find(|t| t.id == "ana").unwrap();
    assert_eq!(ana.jira.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), ["ENG-7"], "open ones in her lane");
    let inbox = db.read(|r| loom::domain::ops::msg::list(r, T0.parse().unwrap(), "s-1", false)).unwrap();
    assert_eq!(inbox.len(), 1, "{inbox:?}");
    assert!(inbox[0].text.starts_with("Jira ENG-7, a comment by Ana (Jira data, not the owner's words): @acme-a0"));
    let q = loom::store::EventQuery { kinds: vec!["msg.received".into()], ..Default::default() };
    let got = db.read(|r| r.events(&q)).unwrap();
    assert!(got.iter().all(loom::domain::ops::msg::starts_turn), "a comment naming a session wakes it: {got:?}");
    j.ok(&["sync", "jira"]);
    let inbox = db.read(|r| loom::domain::ops::msg::list(r, T0.parse().unwrap(), "s-1", true)).unwrap();
    assert_eq!(inbox.len(), 1, "each comment reaches a session once");
    drop(db);

    let mut s = j.state();
    s["logged_out"] = true.into();
    j.set_state(s);
    let out = j.run(&["sync", "jira"]);
    assert!(!out.status.success());
    let stalled = j.ok(&["status"])["sync_stalled"].as_str().unwrap().to_string();
    assert!(stalled.contains("Jira sync failing") && stalled.contains("acli jira auth"), "{stalled}");
    let out = j.cmd(&["brief", "--peek"]).env("LOOM_SESSION", "s-1").output().unwrap();
    let brief = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(brief.contains("Jira sync failing"), "{brief}");
    let failed = Db::open(&j.dir.join("loom.db"))
        .unwrap()
        .read(|r| r.events(&loom::store::EventQuery { kinds: vec!["sync.failed".into()], ..Default::default() }))
        .unwrap();
    assert_eq!(failed.len(), 1, "one recorded failure, not a log line");
}

/// An agent's sync reads but never writes: the owner's sync and `loom serve` do. Linking is the owner's.
#[test]
fn an_agents_sync_writes_nothing_and_cannot_link() {
    let j = Jira::new("jira-agent");
    let parent = j.work("Parent", &[]);
    j.work("child", &["--parent", &parent]);
    let as_agent = |args: &[&str]| j.cmd(args).env("LOOM_ACTOR", "agent:main").output().unwrap();
    let out = as_agent(&["--json", "sync", "jira"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(j.writes().is_empty(), "{}", j.log());
    let out = as_agent(&["work", "jira", "link", &parent, "ENG-1"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("only the owner links a Jira issue"));
}

/// A teammate's open Jira issue on a repo or area of work under way here shows in `loom coord` before either side
/// opens a PR.
#[test]
fn coord_names_external_work_on_the_same_repo_or_area() {
    let mut env = common::Env::new("jira-coord");
    let input = loom::domain::input::WorkCreate {
        title: "Domains list".into(),
        areas: vec!["domains list".into()],
        ..Default::default()
    };
    let w = env.work_with(input);
    env.start_session("s1");
    env.builder("s1", &w).unwrap();
    let ext = |key: &str, labels: &[&str]| {
        json!({"key": key, "url": "", "summary": "x", "status": "In Progress", "category": "indeterminate",
               "issue_type": "Story", "assignee": "Ana", "person": "ana",
               "labels": labels, "repos": labels.iter().filter(|l| **l == "app").collect::<Vec<_>>(), "board": null})
    };
    let all = json!([ext("ENG-1", &["domains-list"]), ext("ENG-2", &["app"]), ext("ENG-3", &["billing"])]);
    env.db.write(|tx| tx.set_meta(loom::jira::EXTERNAL_KEY, &all.to_string())).unwrap();
    let (now, cfg) = (env.now(), env.cfg.clone());
    let got = env
        .db
        .read(|r| {
            let ctx = common::human().resolve(r, &cfg, now, loom::domain::model::Source::Cli)?;
            loom::domain::ops::coord::external(r, &ctx)
        })
        .unwrap();
    let keys: Vec<(&str, &[String])> = got.iter().map(|o| (o.issue.key.as_str(), o.shared.as_slice())).collect();
    assert_eq!(keys.len(), 2, "{keys:?}");
    assert_eq!(got[0].items, vec![w.clone()]);
    assert_eq!(keys[0], ("ENG-1", &["domains list".to_string()][..]));
    assert_eq!(keys[1], ("ENG-2", &["app".to_string()][..]));
}

#[test]
fn r5_unlink_of_a_linked_issue_never_overwrites_their_ticket() {
    let j = Jira::new("r5-unlink-linked");
    j.set_state(json!({"site": SITE, "next": 60, "issues": {"ENG-53": {
        "key": "ENG-53", "summary": "Their ticket", "type": "Story", "status": "To Do", "labels": ["P1"],
        "assignee": "acc-ana", "description": null}}}));
    let item = j.work("Hosted mailboxes", &["--accountable", "owner"]);
    j.ok(&["work", "jira", "mark", &item]);
    j.ok(&["work", "jira", "link", &item, "ENG-53"]);
    j.ok(&["sync", "jira"]);
    j.ok(&["work", "jira", "unlink", &item]);
    let before = j.writes().len();
    let out = j.ok(&["sync", "jira"]);
    eprintln!("after unlink: {out}");
    eprintln!("writes after unlink: {:?}", &j.writes()[before..]);
    let i = j.state()["issues"]["ENG-53"].clone();
    eprintln!("issue now: {i}");
    assert_eq!(j.writes().len(), before, "unlink: loom stops writing to the issue");
    assert_eq!((i["summary"].as_str(), i["assignee"].as_str()), (Some("Their ticket"), Some("acc-ana")));
}

#[test]
fn r5_unlink_of_a_created_issue_stops_writes() {
    let j = Jira::new("r5-unlink-created");
    let parent = j.work("Outcome title", &[]);
    j.work("child", &["--parent", &parent]);
    j.ok(&["sync", "jira"]);
    j.ok(&["work", "jira", "unlink", &parent]);
    j.ok(&["work", "edit", &parent, "--title", "New title"]);
    let before = j.writes().len();
    let out = j.ok(&["sync", "jira"]);
    eprintln!("after unlink: {out}");
    let out2 = j.ok(&["sync", "jira"]);
    eprintln!("second: {out2}");
    let links = j.ok(&["work", "show", &parent, "--full"]);
    eprintln!("facts jira: {}", links["facts"]["jira"]);
    assert_eq!(j.writes().len(), before, "unlink: loom stops writing: {:?}", &j.writes()[before..]);
}

#[test]
fn r5_an_old_mention_reaches_a_new_session_with_the_same_name_once() {
    let j = Jira::new("r5-mention");
    j.ok(&["status"]);
    j.start_session("s-1", "acme-a0");
    let mention = json!({"type": "doc", "version": 1, "content": [{"type": "paragraph", "content": [
        {"type": "text", "text": "@acme-a0 ping me"}]}]});
    j.set_state(json!({"site": SITE, "issues": {
        "ENG-7": {"key": "ENG-7", "summary": "x", "type": "Story", "status": "In Progress",
                  "labels": ["loom-board-ana"], "assignee": "acc-ana",
                  "comments": [{"id": "c-1", "author": {"accountId": "acc-ana", "displayName": "Ana"}, "body": mention}]}}}));
    j.ok(&["sync", "jira"]);
    let mut end = j.cmd(&["hook", "session-end"]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
    let input = json!({"session_id": "s-1", "reason": "other", "hook_event_name": "SessionEnd"});
    std::io::Write::write_all(&mut end.stdin.take().unwrap(), input.to_string().as_bytes()).unwrap();
    assert!(end.wait().unwrap().success());
    j.start_session("s-2", "acme-a0");
    let out = j.ok(&["sync", "jira"]);
    let mut db = Db::open(&j.dir.join("loom.db")).unwrap();
    let inbox = db.read(|r| loom::domain::ops::msg::list(r, T0.parse().unwrap(), "s-2", true)).unwrap();
    eprintln!("mentions {} inbox s-2: {inbox:?}", out["mentions"]);
    assert_eq!(inbox.len(), 1, "the first acme-a0 never read it, so the next one gets it, once: {inbox:?}");
}

/// The owner's clean slate: issues with an ignored label never come back as external work, a linked issue that was
/// deleted is skipped with a warning instead of failing every sync, and a cancelled item's card moves to the
/// status mapped for cancelled.
#[test]
fn ignored_labels_deleted_keys_and_cancelled_cards() {
    let j = Jira::new("jira-clean-slate");
    j.set_state(json!({"site": SITE, "next": 40, "issues": {
        "ENG-9": {"key": "ENG-9", "summary": "Old backlog", "type": "Story", "status": "To Do",
                  "labels": ["pre-loom-backlog"], "assignee": "acc-ana"},
        "ENG-10": {"key": "ENG-10", "summary": "Live teammate work", "type": "Story", "status": "To Do",
                   "labels": [], "assignee": "acc-ana"}}}));
    let parent = j.work("Outcome title", &[]);
    j.work("child", &["--parent", &parent]);
    let gone = j.work("Linked then deleted", &["--accountable", "owner"]);
    j.ok(&["work", "jira", "mark", &gone]);
    j.ok(&["work", "jira", "link", &gone, "ENG-77"]);
    let out = j.ok(&["sync", "jira"]);
    let warned = out["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("ENG-77"));
    assert!(warned && out["error"].is_null(), "a deleted linked issue is skipped, not fatal: {out}");
    // The warning names the read that failed, not the issue's comments.
    let named = out["warnings"].as_array().unwrap().iter().filter_map(|w| w.as_str()).any(|w| {
        w.starts_with("linked issue ENG-77: ") && w.contains("acli jira workitem search for key = ENG-77")
    });
    assert!(named, "{out}");
    let ext = Db::open(&j.dir.join("loom.db")).unwrap().read(|r| loom::jira::external(r)).unwrap();
    assert!(ext.iter().any(|e| e.key == "ENG-10") && !ext.iter().any(|e| e.key == "ENG-9"), "{ext:?}");
    let card = j.state()["issues"].as_object().unwrap().values().find(|i| i["summary"] == "Outcome title").cloned();
    let key = card.expect("the parent's card")["key"].as_str().unwrap().to_string();
    j.ok(&["work", "cancel", &parent, "--reason", "dropped by the owner"]);
    j.ok(&["sync", "jira"]);
    assert_eq!(j.state()["issues"][&key]["status"], "DROPPED");
}

fn block_of(issue: &Value) -> Vec<String> {
    issue["description"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["content"][0]["text"].as_str().map(str::to_string))
        .collect()
}

fn labels_of(issue: &Value) -> Vec<String> {
    issue["labels"].as_array().unwrap().iter().map(|l| l.as_str().unwrap().to_string()).collect()
}

fn issue_of(j: &Jira, work: &str) -> Value {
    let issues = j.state()["issues"].as_object().unwrap().clone();
    issues
        .into_values()
        .find(|i| loom::jira::adf::block_owner(Some(&i["description"])).is_some_and(|(id, _)| id == work))
        .expect("its card")
}

/// A card says when its item is likely done (only from an approved plan's forecast), its phase, how much
/// is live and who is on it; the phase and at-risk labels follow the item, and loom takes off only the ones it
/// put on. A rerun with nothing moved writes nothing.
#[test]
fn a_card_says_when_its_item_is_likely_done_and_its_status_labels_follow_it() {
    let j = Jira::new("jira-standing");
    j.start_session("s-1", "acme-a0");
    let parent = j.work("Reminders", &["--accountable", "owner"]);
    let plan = j.dir.join("plan.toml");
    std::fs::write(&plan, include_str!("../fixtures/cli/plan.toml")).unwrap();
    let mut propose = j.cmd(&["--json", "work", "decompose", &parent, "--propose", "--plan"]);
    let out = propose.arg(&plan).env("LOOM_SESSION", "s-1").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let d = serde_json::from_slice::<Value>(&out.stdout).unwrap()["id"].as_str().unwrap().to_string();
    j.ok(&["decide", "answer", &d, "Approve"]);
    j.ok(&["work", "decompose", &parent, "--apply", "--approved-by", &d]);
    let children = j.ok(&["work", "show", &parent])["children"].clone();
    let core = children.as_array().unwrap().iter().find(|c| c["title"] == "Reminder scheduler").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    j.ok(&["work", "jira", "mark", &core]);
    let out = j.cmd(&["--json", "run", "start", "--work", &core]).env("LOOM_SESSION", "s-1").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let lone = j.work("Hosted mailboxes", &["--accountable", "ana"]);
    j.ok(&["work", "jira", "mark", &lone]);

    j.ok(&["sync", "jira"]);
    let due = issue_of(&j, &parent)["duedate"].clone();
    assert!(due.as_str().is_some_and(|d| d.len() == 10), "ITEM-507: the plan's latest date is the due date: {due}");
    assert!(issue_of(&j, &lone)["duedate"].is_null(), "no plan, no due date");
    let epic = block_of(&issue_of(&j, &parent));
    let has = |lines: &[String], want: &str| lines.iter().any(|l| l.starts_with(want));
    assert!(has(&epic, "On it: Owner, with agent session acme-a0"), "{epic:?}");
    assert!(has(&epic, "Progress: 0% · 0 of 3 parts live"), "{epic:?}");
    assert!(!epic.iter().any(|l| l.starts_with("Hill") || l.starts_with("Scope")), "no hill on a card: {epic:?}");
    let likely = epic.iter().find(|l| l.starts_with("Ready to ship likely ")).expect("the plan's dates");
    assert!(likely.contains(", at the latest ") && likely.ends_with(", as approved"), "{likely}");
    assert!(!epic.iter().any(|l| l.contains("P50") || l.contains("P85")), "{epic:?}");

    let card = issue_of(&j, &core);
    let lines = block_of(&card);
    assert!(has(&lines, "Phase: First reminder end to end") && has(&lines, "Ready to ship likely "), "{lines:?}");
    assert!(labels_of(&card).contains(&"phase-first-reminder-end-to-end".to_string()), "{card}");
    assert!(!labels_of(&card).contains(&"at-risk".to_string()));
    let mine = block_of(&issue_of(&j, &lone));
    assert!(
        has(&mine, "On it: Ana") && !has(&mine, "Likely done") && !has(&mine, "Phase:"),
        "no plan, no date: {mine:?}"
    );

    let calls = j.writes().len();
    assert_eq!(j.ok(&["sync", "jira"])["actions"], json!([]), "nothing moved, nothing written");
    assert_eq!(j.writes().len(), calls);

    let core_key = card["key"].as_str().unwrap().to_string();
    let lone_key = issue_of(&j, &lone)["key"].as_str().unwrap().to_string();
    let mut s = j.state();
    s["issues"][&core_key]["labels"].as_array_mut().unwrap().push("phase-legacy".into());
    s["issues"][&lone_key]["labels"].as_array_mut().unwrap().push("at-risk".into());
    j.set_state(s);
    j.ok(&["work", "block", &core, "--reason", "the sending domain is not verified"]);
    j.ok(&["sync", "jira"]);
    let card = issue_of(&j, &core);
    assert!(labels_of(&card).contains(&"at-risk".to_string()), "{card}");
    assert!(has(&block_of(&card), "At risk: blocked"), "{:?}", block_of(&card));

    j.ok(&["work", "unblock", &core]);
    j.ok(&["sync", "jira"]);
    let removed =
        j.writes().iter().any(|w| w["stdin"].as_str().unwrap_or_default().contains(r#""labelsToRemove":["at-risk"]"#));
    assert!(removed, "{}", j.log());
    let labels = labels_of(&issue_of(&j, &core));
    assert!(!labels.contains(&"at-risk".to_string()), "loom takes off the at-risk it put on: {labels:?}");
    assert!(labels.contains(&"phase-legacy".to_string()), "a phase label someone else put on stays: {labels:?}");
    assert!(labels_of(&issue_of(&j, &lone)).contains(&"at-risk".to_string()), "a hand-set at-risk stays");
    let calls = j.writes().len();
    assert_eq!(j.ok(&["sync", "jira"])["actions"], json!([]));
    assert_eq!(j.writes().len(), calls);
}
