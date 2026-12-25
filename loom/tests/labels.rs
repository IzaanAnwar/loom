//! What people and agents see after `loom work rekey`, through the real binary and `loom serve`: no output names a
//! moved item by the id it was created with (only its detail lists it, as "also known as"), every label shown
//! names its item when sent back, and only item arguments read labels: a title, a body file's path, a child
//! command's arguments and a docs path stay as given.

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

use common::{T0, stand_in, temp_dir, toml_path};
use loom::store::readonly;
use serde_json::Value;

const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");
const WORK: &str = "[work]\nprefix = \"ITEM\"\n";
/// The project the fixture's items move to.
const OPS: &str = "[work]\nprefix = \"ITEM\"\n\n[work.projects.app]\nkey = \"OPS\"\nrepos = [\"acme-app\"]\n";

struct Fixture {
    dir: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Fixture {
    fn config(&self, work: &str) {
        let text = TEST_CONFIG
            .replacen(WORK, work, 1)
            .replace("ancestors = [\"claude\"]", "ancestors = []")
            .replace("clones = \"~/Work/acme\"", &format!("clones = \"{}\"", toml_path(&self.dir.join("clones"))))
            .replace("\"~/Work/acme/.worktrees/.loom-target\"", "\"\"")
            .replace("\"~/Work/acme/.worktrees\"", "\"\"");
        assert!(text.contains("[work.projects.app]") == work.contains("[work.projects.app]"), "the [work] table moved");
        std::fs::write(self.dir.join("loom.toml"), text).unwrap();
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_loom"));
        c.args(args)
            .env("LOOM_DB", self.dir.join("loom.db"))
            .env("LOOM_NOW", T0)
            .env("LOOM_CONFIG", self.dir.join("loom.toml"))
            .env("LOOM_TOKEN_STORE", "file");
        for k in [
            "LOOM_SESSION",
            "LOOM_AGENT",
            "LOOM_RUN",
            "LOOM_ACTOR",
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDECODE",
            "CODEX_THREAD_ID",
        ] {
            c.env_remove(k);
        }
        stand_in::apply(&mut c, &self.dir);
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> Value {
        let out = self.run(&[&["--json"][..], args].concat());
        assert!(out.status.success(), "{args:?}: {}{}", text(&out.stdout), text(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn new_item(&self, title: &str, extra: &[&str]) -> String {
        let args = [&["work", "new", title, "--repo", "acme-app", "--type", "feature", "--horizon", "now"][..], extra]
            .concat();
        self.ok(&args)["work"]["id"].as_str().unwrap().to_string()
    }

    fn column(&self, sql: &str) -> Vec<String> {
        let rows = readonly::query(&self.dir.join("loom.db"), sql, &[], 100).unwrap().rows;
        rows.iter().map(|r| r.values().next().unwrap().as_str().unwrap_or_default().to_string()).collect()
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// Items ITEM-1..4 (a parent, a child it blocks, an ordered one), a comment and a handoff note, none of whose words
/// name an id; then the owner moves the project's items to OPS.
fn rekeyed(name: &str) -> Fixture {
    let fx = Fixture { dir: temp_dir(name) };
    std::fs::create_dir_all(fx.dir.join("clones")).unwrap();
    fx.config(WORK);
    let parent = fx.new_item("Alpha parent", &[]);
    let child = fx.new_item("Beta child", &["--parent", &parent, "--blocked-by", &parent]);
    let held = fx.new_item("Gamma held", &[]);
    fx.new_item("Delta loose", &[]);
    assert_eq!([parent.as_str(), child.as_str(), held.as_str()], ["ITEM-1", "ITEM-2", "ITEM-3"]);
    fx.ok(&["comment", &parent, "-m", "a plain note"]);
    fx.ok(&["work", "handoff", &parent, "-m", "where it stands"]);
    fx.ok(&["work", "order", &held, "--after", &child]);
    fx.ok(&["room", "say", "--to", "all", "--work", &parent, "where the first one stands"]);
    fx.ok(&["search", "reindex"]);
    fx.config(OPS);
    let report = fx.ok(&["work", "rekey", "--project", "app", "--to", "OPS"]);
    assert_eq!(report["moves"].as_array().unwrap().len(), 4, "{report}");
    fx
}

/// `text` without the lines and fields that list earlier labels.
fn shown_part(text: &str) -> String {
    if let Ok(mut v) = serde_json::from_str::<Value>(text) {
        drop_aka(&mut v);
        return v.to_string();
    }
    text.lines().filter(|l| !l.trim_start().starts_with("also known as")).collect::<Vec<_>>().join("\n")
}

fn drop_aka(v: &mut Value) {
    match v {
        Value::Object(m) => {
            m.remove("also_known_as");
            m.values_mut().for_each(drop_aka);
        }
        Value::Array(a) => a.iter_mut().for_each(drop_aka),
        _ => {}
    }
}

/// Where `text` names an id under `key` (any case), with the line around it.
fn mentions(text: &str, key: &str) -> Vec<String> {
    let lower = text.to_ascii_lowercase();
    let needle = format!("{}-", key.to_ascii_lowercase());
    let b = lower.as_bytes();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = lower[from..].find(&needle).map(|i| i + from) {
        let starts = i == 0 || !b[i - 1].is_ascii_alphanumeric();
        let digit = b.get(i + needle.len()).is_some_and(u8::is_ascii_digit);
        if starts && digit {
            let (lo, hi) = (i.saturating_sub(60), (i + 40).min(text.len()));
            out.push(text.get(lo..hi).unwrap_or(&text[i..]).to_string());
        }
        from = i + needle.len();
    }
    out
}

fn labels_in(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for hit in text.match_indices("OPS-") {
        let digits: String = text[hit.0 + 4..].chars().take_while(char::is_ascii_digit).collect();
        let label = format!("OPS-{digits}");
        if !digits.is_empty() && !out.contains(&label) {
            out.push(label);
        }
    }
    out
}

/// What people and agents read from the commands they run on items.
const READS: &[&[&str]] = &[
    &["work", "show", "OPS-1"],
    &["work", "show", "ITEM-2"],
    &["work", "show", "ops-3"],
    &["work", "list"],
    &["work", "why", "OPS-2"],
    &["work", "handoff", "OPS-1"],
    &["work", "find", "Alpha"],
    &["roadmap"],
    &["next"],
    &["feed"],
    &["progress"],
    &["today"],
    &["now"],
    &["brief"],
    &["status"],
    &["decide", "list"],
    &["room", "read"],
    &["search", "Alpha"],
    &["search", "OPS-1"],
];

/// T1: after a rekey no default output names a moved item by the id it was created with, in text or JSON, and
/// every label shown names its item again.
#[test]
fn no_output_names_a_moved_item_by_its_first_id() {
    let fx = rekeyed("labels-cli");
    let mut seen = Vec::new();
    for args in READS {
        for json in [false, true] {
            let all = if json { [&["--json"][..], *args].concat() } else { args.to_vec() };
            let out = fx.run(&all);
            let printed = format!("{}\n{}", text(&out.stdout), text(&out.stderr));
            let hits = mentions(&shown_part(&text(&out.stdout)), "ITEM");
            let hits: Vec<String> = hits.into_iter().chain(mentions(&text(&out.stderr), "ITEM")).collect();
            assert!(hits.is_empty(), "{all:?} names a first id:\n{hits:#?}\n{printed}");
            seen.extend(labels_in(&printed));
        }
    }
    seen.sort();
    seen.dedup();
    assert_eq!(seen, ["OPS-1", "OPS-2", "OPS-3", "OPS-4"]);
    for label in seen {
        let shown = fx.ok(&["work", "show", label.as_str()]);
        assert_eq!(shown["work"]["id"], label.as_str(), "{label} names its item");
    }
    let detail = fx.ok(&["work", "show", "OPS-1"]);
    assert_eq!(detail["also_known_as"], serde_json::json!(["ITEM-1"]));
    let detail = text(&fx.run(&["work", "show", "OPS-1"]).stdout);
    assert!(detail.contains("also known as: ITEM-1"), "{detail}");
}

/// S6: only item arguments read labels. A title, a body file's path and a child command's arguments stay as given.
#[test]
fn only_item_arguments_read_labels() {
    let fx = rekeyed("labels-args");
    std::fs::create_dir_all(fx.dir.join("OPS-1")).unwrap();
    let body = fx.dir.join("OPS-1").join("body.md");
    std::fs::write(&body, "the body in the OPS-1 folder").unwrap();
    let id = fx
        .new_item("OPS-1", &["--parent", "OPS-1", "--blocked-by", "ops-2", "--body-file", &body.display().to_string()]);
    assert_eq!(id, "OPS-5");
    let row = |col: &str| fx.column(&format!("SELECT {col} FROM work WHERE id = 'OPS-5'"));
    assert_eq!(row("title"), ["OPS-1"], "a title is text");
    assert_eq!(row("body_md"), ["the body in the OPS-1 folder"], "the body file was read from the OPS-1 folder");
    assert_eq!(row("parent_id"), ["ITEM-1"], "--parent names the item");
    assert_eq!(fx.column("SELECT blocked_by FROM work_dep WHERE work_id = 'OPS-5'"), ["ITEM-2"]);
    let child = fx.run(&["lock", "run", "devserver", "--", "echo", "OPS-1", "ITEM-1"]);
    assert_eq!(text(&child.stdout).trim(), "OPS-1 ITEM-1", "a child command's arguments run as given");
}

/// What people and agents change on items, by label: each names the item it reads, and nothing it prints, on
/// stdout or stderr, names an item by its first id (S20: a similar title's warning included).
const WRITES: &[&[&str]] = &[
    &["comment", "OPS-1", "-m", "a second note"],
    &["work", "edit", "ops-3", "--title", "Gamma held still"],
    &["work", "handoff", "OPS-2", "-m", "the child's state"],
    &["room", "say", "--to", "all", "--work", "OPS-2", "about the child"],
    &["work", "new", "Alpha parent", "--repo", "acme-app", "--type", "feature"],
];

/// Class B: every surface reads any label as its item and shows only labels: what is changed by label (stored under
/// the item's identity, the log included), the item's room stream (S14), `in:` and a doc key in search (S19, S18),
/// and a Jira parent, which is Jira's key, not an item (S15).
#[test]
fn every_surface_reads_a_label_as_its_item() {
    let fx = rekeyed("labels-surfaces");
    for args in WRITES {
        let out = fx.run(args);
        let printed = format!("{}\n{}", text(&out.stdout), text(&out.stderr));
        assert!(out.status.success(), "{args:?}: {printed}");
        let hits = mentions(&printed, "ITEM");
        assert!(hits.is_empty(), "{args:?} names a first id:\n{hits:#?}\n{printed}");
    }
    let on = |id: &str| fx.column(&format!("SELECT CAST(count(*) AS TEXT) FROM comment WHERE work_id = '{id}'"));
    assert_eq!(on("ITEM-1"), ["2"], "the comment by label is on the item");
    assert_eq!(fx.column("SELECT title FROM work WHERE id = 'ITEM-3'"), ["Gamma held still"]);
    let strays =
        fx.column("SELECT group_concat(DISTINCT work_id) FROM event WHERE work_id NOT IN (SELECT id FROM work)");
    assert_eq!(strays, [""], "the log names every item by its identity, whatever a write was given");

    let posts = |channel: &str| fx.ok(&["room", "stream", channel])["posts"].as_array().unwrap().len();
    assert!(posts("ITEM-1") > 0 && posts("OPS-2") > 0, "the fixture posted on both items");
    for (label, first) in [("OPS-1", "ITEM-1"), ("ops-1", "ITEM-1"), ("OPS-2", "ITEM-2")] {
        assert_eq!(posts(label), posts(first), "the room stream by {label} shows the item's posts");
    }

    let found = |q: &str| fx.ok(&["search", q])["results"].as_array().unwrap().len();
    assert!(found("in:ITEM-1") > 0, "the fixture indexed the item's docs");
    assert_eq!(found("in:OPS-1"), found("in:ITEM-1"), "in: reads a label");

    let children = |parent: &str| -> Vec<String> {
        let list = fx.ok(&["work", "list", "--parent", parent]);
        list.as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap().to_string()).collect()
    };
    for parent in ["OPS-1", "ops-1", "ITEM-1"] {
        assert_eq!(children(parent), ["OPS-2"], "S21: --parent {parent} lists the moved epic's child");
    }

    fx.ok(&["work", "jira", "mark", "OPS-2", "--parent", "OPS-1"]);
    let marked =
        fx.column("SELECT work_id || ' ' || json_extract(data, '$.parent') FROM event WHERE type = 'jira.marked'");
    assert_eq!(marked, ["ITEM-2 OPS-1"], "the item by label; the Jira parent as written");
}

struct Server {
    child: Child,
    port: u16,
    token: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn serve(fx: &Fixture) -> Server {
    let mut child =
        fx.cmd(&["serve", "--port", "0", "--no-sync"]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let port = line.split("127.0.0.1:").nth(1).and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next());
    let token = std::fs::read_to_string(fx.dir.join("serve.token")).unwrap();
    Server { child, port: port.unwrap().parse().unwrap(), token }
}

fn get(s: &Server, path: &str) -> (u16, String) {
    call(s, "GET", path, "")
}

fn post(s: &Server, path: &str, body: &Value) -> (u16, String) {
    call(s, "POST", path, &body.to_string())
}

fn call(s: &Server, method: &str, path: &str, body: &str) -> (u16, String) {
    let mut conn = TcpStream::connect(("127.0.0.1", s.port)).unwrap();
    conn.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\n\
         Cookie: loom_token={}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        s.token,
        body.len(),
        port = s.port,
    );
    conn.write_all(req.as_bytes()).unwrap();
    let mut raw = String::new();
    conn.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    (head.split(' ').nth(1).unwrap().parse().unwrap(), dechunk(head, body))
}

/// A chunked body's data.
fn dechunk(head: &str, body: &str) -> String {
    if !head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        return body.to_string();
    }
    let mut out = String::new();
    let mut rest = body;
    while let Some((size, after)) = rest.split_once("\r\n") {
        let n = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
        if n == 0 {
            break;
        }
        out.push_str(&after[..n.min(after.len())]);
        rest = after.get(n + 2..).unwrap_or("");
    }
    out
}

/// What the board reads: every page without a parameter but the live streams, and the item routes by label.
const BOARD_READS: &[&str] = &[
    "/api/board",
    "/api/coord",
    "/api/planned",
    "/api/roadmap",
    "/api/overview",
    "/api/today",
    "/api/room",
    "/api/room/channels",
    "/api/room/threads",
    "/api/room/digest",
    "/api/room/pins",
    "/api/room/owner",
    "/api/room/items",
    "/api/room/desk",
    "/api/artefacts",
    "/api/events",
    "/api/feed",
    "/api/progress",
    "/api/decisions",
    "/api/now",
    "/api/cards",
    "/api/epics",
    "/api/agents",
    "/api/home",
    "/api/releases",
    "/api/status",
    "/api/flow",
    "/api/digest",
    "/api/search?q=Alpha",
    "/api/search?q=OPS-1",
    "/api/work/OPS-1",
    "/api/work/ITEM-1",
    "/api/work/ops-2/why",
    "/api/room/threads/OPS-1",
    "/api/epics/OPS-1",
    "/api/events?work=OPS-1",
];

/// T1 on the board, and S7: an item route reads a label; a docs path stays as sent.
#[test]
fn the_board_shows_labels_and_reads_them_only_where_an_item_belongs() {
    let fx = rekeyed("labels-board");
    for folder in ["OPS-1", "ITEM-1"] {
        std::fs::create_dir_all(fx.dir.join("clones").join(folder)).unwrap();
        std::fs::write(fx.dir.join("clones").join(folder).join("notes.md"), format!("# in {folder}\n")).unwrap();
    }
    let s = serve(&fx);
    for path in BOARD_READS {
        let (status, body) = get(&s, path);
        let hits = mentions(&shown_part(&body), "ITEM");
        assert!(hits.is_empty(), "{path} ({status}) names a first id:\n{hits:#?}\n{body}");
    }
    let (status, body) = get(&s, "/api/work/OPS-1");
    assert_eq!(status, 200, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["work"]["id"], "OPS-1");
    assert_eq!(v["also_known_as"], serde_json::json!(["ITEM-1"]));
    for epic in ["OPS-1", "ITEM-1"] {
        let (status, body) = get(&s, &format!("/api/plans/{epic}/burnup"));
        assert_eq!(status, 200, "{body}");
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["scope"].as_array().and_then(|s| s.last()), Some(&Value::from(1)), "S21: {epic}'s child: {body}");
    }
    let (status, body) = get(&s, "/api/search/preview?id=work:OPS-1");
    assert_eq!(status, 200, "a doc key reads a label: {body}");
    let (status, body) = get(&s, "/api/room/stream?channel=OPS-1");
    assert_eq!(status, 200, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert!(v["posts"].as_array().is_some_and(|p| !p.is_empty()), "the item's stream by label: {body}");
    let (status, body) = post(&s, "/api/room/read", &serde_json::json!({"channel": "OPS-1"}));
    assert_eq!(status, 200, "{body}");
    let cursors = fx.column("SELECT key FROM meta WHERE key LIKE 'room.read.%' ORDER BY key");
    assert_eq!(cursors, ["room.read.ITEM-1"], "the read cursor is the item's, whichever label read it");
    // The raw-file route spells a Unix absolute path.
    #[cfg(unix)]
    {
        let clones = fx.dir.join("clones").canonicalize().unwrap();
        for folder in ["OPS-1", "ITEM-1"] {
            let path = format!("/api/docs/file{}", Path::new(&clones).join(folder).join("notes.md").display());
            let (status, body) = get(&s, &path);
            assert_eq!((status, body.trim()), (200, format!("# in {folder}").as_str()), "{path}");
        }
    }
}
