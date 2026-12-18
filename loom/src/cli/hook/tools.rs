//! What a finished tool call tells loom: the events PostToolUse records, read from its input and output.

use serde_json::{Value, json};

use super::shell;
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::mask::mask_command;

const MAX_SUBJECT: usize = 2000;
const COMMIT_SUBJECT: usize = 200;
const TEST_PATTERNS: &[&str] = &[
    "cargo test",
    "cargo nextest",
    "mvn test",
    "mvn verify",
    "mvnw test",
    "mvnw verify",
    "gradle test",
    "gradlew test",
    "pnpm test",
    "npm test",
    "yarn test",
    "bun test",
    "go test",
    "pytest",
    "playwright test",
    "vitest",
    "jest",
    "make test",
    "make e2e",
    "claude plugin test",
];
const FILE_TOOLS: &[&str] = &["Edit", "Write", "MultiEdit", "NotebookEdit"];

/// One event a tool call produced, before attribution.
#[derive(Debug, PartialEq)]
pub struct Fact {
    pub kind: &'static str,
    pub subject: String,
    pub outcome: Option<&'static str>,
    pub data: Value,
}

impl Fact {
    fn new(kind: &'static str, subject: impl Into<String>, data: Value) -> Fact {
        Fact { kind, subject: clip(subject.into()), outcome: None, data }
    }

    fn outcome(mut self, ok: bool) -> Fact {
        self.outcome = Some(if ok { "ok" } else { "fail" });
        self
    }
}

fn clip(mut s: String) -> String {
    if s.len() > MAX_SUBJECT {
        let mut end = MAX_SUBJECT;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s.push('…');
    }
    s
}

/// The tool's outcome as PostToolUse (`failure: None`) or PostToolUseFailure (`failure: Some(error)`) reports it.
pub struct Call<'a> {
    pub tool: &'a str,
    pub input: &'a Value,
    pub response: &'a Value,
    pub failure: Option<&'a str>,
    pub cwd: Option<&'a str>,
}

pub fn facts(cfg: &Config, call: &Call) -> Vec<Fact> {
    let ok = call.failure.is_none();
    if FILE_TOOLS.contains(&call.tool) {
        let path = ["file_path", "notebook_path"].iter().find_map(|k| call.input.get(*k).and_then(Value::as_str));
        return path
            .map(|p| Fact::new(ty::FILE_CHANGED, p, json!({"tool": call.tool})).outcome(ok))
            .into_iter()
            .collect();
    }
    if let Some(f) = job_fact(call) {
        return vec![f];
    }
    if let Some(f) = loaded_fact(call) {
        return vec![f];
    }
    if call.tool != "Bash" {
        return Vec::new();
    }
    let Some(command) = call.input.get("command").and_then(Value::as_str) else { return Vec::new() };
    let exit = call.failure.map_or(0, exit_code);
    let masked = mask_command(command);
    let data = json!({"exit": exit});
    let mut out = vec![Fact::new(ty::TOOL_BASH, masked.clone(), data).outcome(ok)];
    let text = |k: &str| call.response.get(k).and_then(Value::as_str).unwrap_or("");
    let output = format!("{}\n{}\n{}", text("stdout"), text("stderr"), call.failure.unwrap_or(""));
    let simples = shell::expand(command);
    match call.cwd {
        Some(cwd) => {
            let walked = super::coord::walk(&simples, cwd);
            // Where the command ended up: the session card reads its worktree, so its item, from this.
            let last = walked.last().map_or(cwd, |(_, d)| d.as_str());
            out[0].data["dir"] = json!(last);
            // Where it started: the directory a `gh` read without `-R` names its repository by (`poll`).
            out[0].data["cwd"] = json!(cwd);
            for (simple, dir) in &walked {
                command_facts(cfg, &simple.words, ok, &output, Some(dir), &masked, &mut out);
            }
        }
        None => {
            for simple in &simples {
                command_facts(cfg, &simple.words, ok, &output, None, &masked, &mut out);
            }
        }
    }
    if ok {
        let id = ["backgroundTaskId", "shellId", "bash_id", "task_id"]
            .iter()
            .find_map(|k| call.response.get(*k).and_then(Value::as_str).filter(|s| !s.is_empty()));
        if let Some(id) = id {
            out.push(Fact::new(ty::JOB_STARTED, id, json!({"command": clip(masked)})).outcome(true));
        }
    }
    out
}

/// A skill invoked, or an instruction file (AGENTS.md, CLAUDE.md, a SKILL.md, MEMORY.md) read: what the session had
/// loaded when something later goes wrong (the mistake history).
fn loaded_fact(call: &Call) -> Option<Fact> {
    if call.failure.is_some() {
        return None;
    }
    match call.tool {
        "Skill" => call.input.get("skill").and_then(Value::as_str).map(|s| Fact::new(ty::SKILL_INVOKED, s, json!({}))),
        "Read" => call
            .input
            .get("file_path")
            .and_then(Value::as_str)
            .filter(|p| crate::cli::transcript::instruction_file(p))
            .map(|p| Fact::new(ty::INSTRUCTIONS_READ, p, json!({}))),
        _ => None,
    }
}

/// A background job ending: stopped by its run, or read back finished.
fn job_fact(call: &Call) -> Option<Fact> {
    if call.failure.is_some() {
        return None;
    }
    fn id_in(v: &Value) -> Option<&str> {
        ["task_id", "shell_id", "bash_id", "taskId", "shellId", "id"]
            .iter()
            .find_map(|k| v.get(*k).and_then(Value::as_str))
    }
    match call.tool {
        "TaskStop" | "KillShell" | "KillBash" => {
            id_in(call.input).map(|id| Fact::new(ty::JOB_ENDED, id, json!({"how": "stopped"})).outcome(true))
        }
        "TaskOutput" | "BashOutput" => {
            let task = call.response.get("task").unwrap_or(call.response);
            let status = task.get("status").and_then(Value::as_str).unwrap_or_default();
            ["completed", "failed", "killed", "exited", "stopped"]
                .contains(&status)
                .then(|| id_in(call.input))
                .flatten()
                .map(|id| Fact::new(ty::JOB_ENDED, id, json!({"how": status})).outcome(true))
        }
        _ => None,
    }
}

fn command_facts(
    cfg: &Config,
    cmd: &[String],
    ok: bool,
    output: &str,
    cwd: Option<&str>,
    masked: &str,
    out: &mut Vec<Fact>,
) {
    if is_test(cfg, cmd) {
        out.push(
            Fact::new(ty::TEST_RAN, masked, json!({"program": shell::split_program(cmd).map(|(p, _)| p)})).outcome(ok),
        );
    }
    if let Some((sub, args)) = shell::git_sub(cmd) {
        if !ok {
            return;
        }
        let dir = super::coord::git_dir(cmd, cwd).or_else(|| cwd.map(str::to_string));
        let repo = dir
            .as_deref()
            .and_then(|d| cfg.gh.repo_for_path(d))
            .and_then(|name| cfg.gh.full_for_name(&name));
        match sub {
            "commit" => {
                if let Some((branch, sha, subject)) = commit_line(output) {
                    let message: String = mask_command(&subject).chars().take(COMMIT_SUBJECT).collect();
                    out.push(
                        Fact::new(
                            ty::GIT_COMMIT,
                            sha,
                            json!({"branch": branch, "message": message, "repo": repo, "dir": dir}),
                        )
                        .outcome(true),
                    );
                }
            }
            "push" => {
                let refs = pushed_refs(output);
                let branch =
                    refs.first().cloned().or_else(|| positional(args, &["-o", "--push-option"]).get(1).cloned());
                let dry_run = args.iter().any(|a| a == "--dry-run" || a == "-n");
                let changed = !dry_run && moved_a_ref(output);
                if let Some(b) = branch {
                    let moves: Vec<Value> = if dry_run { Vec::new() } else { pushed_moves(output) };
                    let data = json!({"refs": refs, "repo": repo, "dir": dir, "changed": changed, "moves": moves});
                    out.push(Fact::new(ty::GIT_PUSH, b, data).outcome(true));
                }
            }
            "worktree" if args.first().map(String::as_str) == Some("add") => {
                let rest = &args[1..];
                let branch = flag_value(rest, &["-b", "-B"]);
                if let Some(path) = positional(rest, &["-b", "-B", "--reason"]).first() {
                    let full = match dir.as_deref() {
                        Some(d) if !path.starts_with('/') => format!("{}/{path}", d.trim_end_matches('/')),
                        _ => path.clone(),
                    };
                    out.push(Fact::new(ty::WORKTREE_ADDED, full, json!({"branch": branch})).outcome(true));
                }
            }
            _ => {}
        }
    }
    if ok && shell::gh_pr_sub(cmd).is_some_and(|(sub, _)| sub == "create") {
        for word in output.split_whitespace() {
            if let Some((repo, number)) = shell::parse_pr_url(word) {
                let url = format!("https://github.com/{repo}/pull/{number}");
                out.push(Fact::new(ty::PR_LINKED, url, json!({"repo": repo, "number": number})).outcome(true));
                break;
            }
        }
    }
}

fn is_test(cfg: &Config, cmd: &[String]) -> bool {
    let configured = cfg.domain.values().flat_map(|d| d.commands.iter().map(String::as_str));
    TEST_PATTERNS.iter().copied().chain(configured).any(|p| shell::matches_pattern(cmd, p))
        || shell::program(cmd).first().is_some_and(|w| w.ends_with(".test.sh"))
}

/// "Exit code 3" in a PostToolUseFailure error; 1 when it names none.
fn exit_code(error: &str) -> i64 {
    error
        .split_once("Exit code ")
        .and_then(|(_, rest)| rest.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|n| n.parse().ok())
        .unwrap_or(1)
}

/// `[branch sha] message` or `[branch (root-commit) sha] message`.
/// `[branch sha] subject` from `git commit`'s output.
fn commit_line(output: &str) -> Option<(String, String, String)> {
    output.lines().find_map(|l| {
        let (inner, subject) = l.trim().strip_prefix('[')?.split_once(']')?;
        let words: Vec<&str> = inner.split_whitespace().collect();
        let (branch, sha) = (words.first()?, words.last()?);
        (words.len() >= 2 && sha.len() >= 7 && sha.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| (branch.to_string(), sha.to_string(), subject.trim().to_string()))
    })
}

/// One ref line of `git push`'s report: its flag (`' '` a fast-forward, `*` new, `+` forced, `-` deleted, `!`
/// rejected, `=` up to date) and the remote ref it names, if it names one. Git writes it for people
/// (`   a1..b2  x -> x`, ` * [new branch]  x -> x`, ` - [deleted]  x`) or, with `--porcelain`, as
/// `<flag>\t<from>:<to>\t<summary>`. Any other line, even one with an arrow in it, is not a ref line.
fn ref_line(line: &str) -> Option<(char, Option<String>)> {
    if let Some((flag, rest)) = line.split_once('\t').filter(|(f, _)| f.len() == 1) {
        let flag = flag.chars().next().filter(|c| " *+-!=".contains(*c))?;
        let to = rest.split('\t').next()?.split_once(':')?.1;
        return Some((flag, Some(to.trim_start_matches("refs/heads/").to_string())));
    }
    let first = line.split_whitespace().next()?;
    let flag = match first {
        _ if !line.starts_with(' ') => return None,
        "*" | "+" | "-" | "!" | "=" => first.chars().next()?,
        _ if first.contains("..") => ' ',
        _ => return None,
    };
    let to = line.split_once(" -> ").and_then(|(_, to)| to.split_whitespace().next()).map(str::to_string);
    Some((flag, to.filter(|t| !t.is_empty())))
}

/// Whether a push that succeeded moved a ref on the remote: a ref line neither rejected nor already up to date, or,
/// when git printed no ref line (`--quiet`, or output loom did not see), anything but "Everything up-to-date".
fn moved_a_ref(output: &str) -> bool {
    let flags: Vec<char> = output.lines().filter_map(ref_line).map(|(flag, _)| flag).collect();
    if flags.is_empty() {
        return !output.contains("Everything up-to-date");
    }
    flags.iter().any(|flag| !matches!(flag, '!' | '='))
}

/// The remote refs a push named on its ref lines.
fn pushed_refs(output: &str) -> Vec<String> {
    output.lines().filter_map(ref_line).filter_map(|(_, to)| to).collect()
}

/// Each branch a push moved from one commit to another, as git names them (short shas): `{branch, from, to}`. A
/// wait on that branch's PR reads them, so the pusher's own push is never taken for someone else's move.
fn pushed_moves(output: &str) -> Vec<Value> {
    output
        .lines()
        .filter_map(|line| {
            let (flag, branch) = ref_line(line)?;
            let (from, to) = sha_range(line).filter(|_| matches!(flag, ' ' | '+'))?;
            Some(json!({"branch": branch?, "from": from, "to": to}))
        })
        .collect()
}

/// The commits a fast-forward or forced ref line moved between: `a1b2c3d..e4f5a6b` (`...` when forced), the first
/// word of a line git writes for people, or a porcelain line's summary.
fn sha_range(line: &str) -> Option<(String, String)> {
    let range = match line.split('\t').nth(2) {
        Some(summary) => summary.split_whitespace().next()?,
        None => line.split_whitespace().find(|w| w.contains(".."))?,
    };
    let (from, to) = range.split_once("...").or_else(|| range.split_once(".."))?;
    let is_sha = |s: &str| s.len() >= 7 && s.chars().all(|c| c.is_ascii_hexdigit());
    (is_sha(from) && is_sha(to)).then(|| (from.to_string(), to.to_string()))
}

fn flag_value(args: &[String], flags: &[&str]) -> Option<String> {
    args.iter().position(|a| flags.contains(&a.as_str())).and_then(|i| args.get(i + 1)).cloned()
}

/// Arguments that are not flags nor the values of `value_flags`.
fn positional(args: &[String], value_flags: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut skip = false;
    for a in args {
        if skip {
            skip = false;
        } else if value_flags.contains(&a.as_str()) {
            skip = true;
        } else if !a.starts_with('-') {
            out.push(a.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, TEST_CONFIG};

    fn bash(command: &str, stdout: &str, failure: Option<&str>) -> Vec<Fact> {
        let cfg = Config::parse(TEST_CONFIG, "test").unwrap();
        let input = json!({"command": command});
        let response = json!({"stdout": stdout, "stderr": ""});
        facts(&cfg, &Call { tool: "Bash", input: &input, response: &response, failure, cwd: Some("/repo") })
    }

    fn kinds(f: &[Fact]) -> Vec<&str> {
        f.iter().map(|f| f.kind).collect()
    }

    #[test]
    fn bash_is_recorded_masked_with_its_exit() {
        let f = bash("FOO_TOKEN=abc gh api user", "", Some("Exit code 4\nboom"));
        assert_eq!(f[0].subject, "FOO_TOKEN=*** gh api user");
        assert_eq!((f[0].outcome, f[0].data["exit"].as_i64()), (Some("fail"), Some(4)));
    }

    #[test]
    fn git_commit_push_and_worktree() {
        let f = bash(
            "git add -A && git commit -m 'x' && git push -u origin cer-1-x",
            "[cer-1-x 3f9a2c1] x\n 1 file changed\n * [new branch]      cer-1-x -> cer-1-x\n",
            None,
        );
        assert_eq!(kinds(&f), ["tool.bash", "git.commit", "git.push"]);
        assert_eq!((f[1].subject.as_str(), f[1].data["branch"].as_str()), ("3f9a2c1", Some("cer-1-x")));
        assert_eq!(f[1].data["message"], "x");
        assert_eq!(f[2].subject, "cer-1-x");
        let f = bash("git worktree add -b cer-2-y ../wt/cer-2 origin/main", "", None);
        assert_eq!((f[1].kind, f[1].subject.as_str()), ("worktree.added", "/repo/../wt/cer-2"));
        assert_eq!(f[1].data["branch"], "cer-2-y");
        let f = bash("git -C app worktree add .wt/cer-3 cer-3-z", "", None);
        assert_eq!(f[1].subject, "/repo/app/.wt/cer-3", "relative to the directory git runs in");
        assert_eq!(f[1].data["branch"], serde_json::Value::Null);
    }

    #[test]
    fn pr_create_links_the_pr() {
        let f = bash("gh pr create --fill", "https://github.com/acme/w/pull/12\n", None);
        assert_eq!((f[1].kind, f[1].subject.as_str()), ("pr.linked", "https://github.com/acme/w/pull/12"));
    }

    #[test]
    fn tests_inside_and_outside_the_heavy_lock() {
        let f = bash("loom lock run heavy -- cargo test -p loom", "", Some("Exit code 101"));
        assert_eq!(kinds(&f), ["tool.bash", "test.ran"]);
        assert_eq!((f[1].subject.as_str(), f[1].outcome), ("loom lock run heavy -- cargo test -p loom", Some("fail")));
        assert_eq!(kinds(&bash("bash -c 'cargo test'", "", None)), ["tool.bash", "test.ran"]);
        assert_eq!(kinds(&bash("tests/hooks.test.sh", "", None)), ["tool.bash", "test.ran"]);
        assert_eq!(kinds(&bash("echo cargo test", "", None)), ["tool.bash"]);
    }

    #[test]
    fn test_runs_store_the_masked_command_as_written() {
        let f = bash(r#"FOO_TOKEN="a b" cargo test"#, "", None);
        assert_eq!(kinds(&f), ["tool.bash", "test.ran"]);
        assert!(!f[1].subject.contains('b'), "{}", f[1].subject);
        assert_eq!(f[1].subject, f[0].subject);
    }

    #[test]
    fn a_failed_commit_records_no_sha() {
        assert_eq!(kinds(&bash("git commit -m x", "[main abc1234] x", Some("Exit code 1"))), ["tool.bash"]);
    }

    #[test]
    fn hook_commands_mask_through_the_shared_masker() {
        for (raw, stored) in [
            ("FOO_TOKEN=abc gh api user", "FOO_TOKEN=*** gh api user"),
            ("STRIPE_API_KEY=sk_x make", "STRIPE_API_KEY=*** make"),
            ("LOOM_DB=/tmp/x.db loom status", "LOOM_DB=*** loom status"),
            ("tool --token abc123 --password=hunter2", "tool --token *** --password=***"),
            (
                r#"curl -H "Authorization: Bearer eyJhbGciOi" https://x"#,
                r#"curl -H "Authorization: Bearer ***" https://x"#,
            ),
            ("git clone https://bot:s3cret@github.com/a/b", "git clone https://***@github.com/a/b"),
            ("open https://github.com/a/b", "open https://github.com/a/b"),
            ("echo ghp_ABCDEFGHijklmnop1234 done", "echo ghp_*** done"),
            (r#"x "key: sk_live_0123456789abcdef""#, r#"x "key: ***""#),
            ("aws AKIAIOSFODNN7EXAMPLE", "aws AKIA***"),
            ("git checkout task-runner", "git checkout task-runner"),
            ("ls sk-short", "ls sk-short"),
        ] {
            assert_eq!(bash(raw, "", None)[0].subject, stored, "{raw}");
        }
    }

    #[test]
    fn a_quoted_secret_with_spaces_is_masked_whole() {
        let stored = &bash("export DB_PASSWORD='p a s s'; psql", "", None)[0].subject;
        assert!(!stored.contains("a s s"), "{stored}");
    }

    #[test]
    fn file_tools() {
        let cfg = Config::parse(TEST_CONFIG, "test").unwrap();
        let input = json!({"file_path": "/repo/a.rs"});
        let f = facts(&cfg, &Call { tool: "Edit", input: &input, response: &Value::Null, failure: None, cwd: None });
        assert_eq!((f[0].kind, f[0].subject.as_str()), ("file.changed", "/repo/a.rs"));
        let none = facts(&cfg, &Call { tool: "Read", input: &input, response: &Value::Null, failure: None, cwd: None });
        assert!(none.is_empty());
    }

    #[test]
    fn only_gits_ref_lines_name_a_pushed_branch() {
        let out = "To github.com:o/r.git\n   1a2b3c4..5d6e7f8  cer-1-x -> cer-1-x\n * [new branch]      cer-2 -> cer-2\n \
                   + 1a2b...3c4d main -> main (forced update)\nuser -> password\n";
        assert_eq!(pushed_refs(out), ["cer-1-x", "cer-2", "main"]);
        assert_eq!(pushed_refs("*\trefs/heads/cer-3:refs/heads/cer-3\t[new branch]\nDone\n"), ["cer-3"]);
    }

    /// Review S22 and S37: a push that succeeded moved a head unless every ref line says rejected or up to date, it
    /// was a dry run, or git said "Everything up-to-date"; with no ref line at all (`--quiet`), it moved one.
    #[test]
    fn a_push_moved_a_ref_unless_git_says_it_moved_none() {
        let cases = [
            ("rejected", "To github.com:o/r.git\n ! [rejected]        cer-1 -> cer-1 (fetch first)\n", false),
            ("up to date", "To github.com:o/r.git\n = [up to date]      cer-1 -> cer-1\n", false),
            ("everything up to date", "Everything up-to-date\n", false),
            ("fast-forward", "To github.com:o/r.git\n   1a2b3c4..5d6e7f8  cer-1 -> cer-1\n", true),
            ("new branch", " * [new branch]      cer-1 -> cer-1\n", true),
            ("deleted", " - [deleted]         cer-1\n", true),
            ("one rejected, one moved", " ! [rejected]  a -> a (fetch first)\n   1a..2b  b -> b\n", true),
            ("quiet", "", true),
            ("porcelain fast-forward", "To github.com:o/r.git\n \trefs/heads/a:refs/heads/a\t1a..2b\nDone\n", true),
            (
                "porcelain up to date",
                "To github.com:o/r.git\n=\trefs/heads/a:refs/heads/a\t[up to date]\nDone\n",
                false,
            ),
            ("porcelain rejected", "!\trefs/heads/a:refs/heads/a\t[rejected] (fetch first)\nDone\n", false),
        ];
        for (name, output, moved) in cases {
            assert_eq!(moved_a_ref(output), moved, "{name}");
        }
        for (name, output, moves) in [
            ("fast-forward", "   1a2b3c4..5d6e7f8  cer-1 -> cer-1\n", json!([["cer-1", "1a2b3c4", "5d6e7f8"]])),
            (
                "forced",
                " + 1a2b3c4...5d6e7f8 cer-1 -> cer-1 (forced update)\n",
                json!([["cer-1", "1a2b3c4", "5d6e7f8"]]),
            ),
            (
                "porcelain",
                " \trefs/heads/cer-1:refs/heads/cer-1\t1a2b3c4..5d6e7f8\nDone\n",
                json!([["cer-1", "1a2b3c4", "5d6e7f8"]]),
            ),
            ("new branch", " * [new branch]      cer-1 -> cer-1\n", json!([])),
            ("rejected", " ! [rejected]        cer-1 -> cer-1 (fetch first)\n", json!([])),
        ] {
            let facts = bash("git push origin cer-1", output, None);
            let push = facts.into_iter().find(|f| f.kind == ty::GIT_PUSH).expect("a push fact");
            let got: Vec<Value> = push.data["moves"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| json!([m["branch"], m["from"], m["to"]]))
                .collect();
            assert_eq!(Value::Array(got), moves, "{name}");
        }
        for dry in ["git push --dry-run origin cer-1", "git push -n origin cer-1"] {
            let facts = bash(dry, " * [new branch]      cer-1 -> cer-1\n", None);
            let push = facts.into_iter().find(|f| f.kind == ty::GIT_PUSH).expect("a push fact");
            assert_eq!(push.data["changed"], json!(false), "a dry run moves nothing: {dry}");
        }
    }
}
