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
    "swift test",
    "dotnet test",
    "xcodebuild test",
    "deno test",
    "ctest",
    "rspec",
    "bundle exec rspec",
    "mix test",
    "npm run test",
    "pnpm run test",
    "yarn run test",
    "bun run test",
    "python -m pytest",
    "python3 -m pytest",
    "uv run pytest",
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
    let mut out = vec![Fact::new(ty::TOOL_BASH, masked.clone(), json!({"exit": exit})).outcome(ok)];
    let text = |k: &str| call.response.get(k).and_then(Value::as_str).unwrap_or("");
    let output = format!("{}\n{}\n{}", text("stdout"), text("stderr"), call.failure.unwrap_or(""));
    let simples = shell::expand(command);
    let first = out.len();
    let script = summary_script(command);
    match call.cwd {
        Some(cwd) => {
            let walked = super::coord::walk(&simples, cwd);
            // Where the command ended up: the session card reads its worktree, so its item, from this.
            let last = walked.last().map_or(cwd, |(_, d)| d.as_str());
            out[0].data["dir"] = json!(last);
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
    // A script that runs the tests (a wrapper around a lock or a target dir) shows a runner's summary.
    if let Some(script) = &script
        && !out[first..].iter().any(|f| f.kind == ty::TEST_RAN)
        && let Some(passed) = runner_summary(&output)
    {
        out.push(Fact::new(ty::TEST_RAN, &masked, json!({"program": script, "via": "summary"})).outcome(ok && passed));
    }
    let id = ["backgroundTaskId", "shellId", "bash_id", "task_id"]
        .iter()
        .find_map(|k| call.response.get(*k).and_then(Value::as_str).filter(|s| !s.is_empty()));
    // CER-856: a test command sent to the background has only started: it passes or fails when it is read back
    // finished (`job_test_ran`), never at its launch.
    let background = id.is_some() || call.input.get("run_in_background").and_then(Value::as_bool) == Some(true);
    let mut test = false;
    if background {
        let before = out.len();
        let mut i = first;
        while i < out.len() {
            if out[i].kind == ty::TEST_RAN {
                out.remove(i);
            } else {
                i += 1;
            }
        }
        test = out.len() < before;
    }
    if ok && let Some(id) = id {
        let mut data = json!({"command": clip(masked)});
        if test {
            data["test"] = json!(true);
        } else if let Some(script) = script {
            // A script's run is known by the runner's summary it prints, read back when the job ends.
            data["script"] = json!(script);
        }
        out.push(Fact::new(ty::JOB_STARTED, id, data).outcome(true));
    }
    out
}

/// A background test command read back finished (`started` its `job.started` fact's data, `ended` the `job.ended`
/// fact of the read): its test run, with the job's command and the outcome the read reported. A script's job counts
/// by the runner's summary its read-back showed. None when the job ran no tests, was stopped before it ended, or
/// exited with no exit code.
pub fn job_test_ran(started: &Value, ended: &Fact) -> Option<Fact> {
    if ended.kind != ty::JOB_ENDED {
        return None;
    }
    let command = started.get("command").and_then(Value::as_str)?;
    let how = ended.data.get("how").and_then(Value::as_str).unwrap_or_default();
    let exit = ended.data.get("exit").and_then(Value::as_i64);
    let ok = match (how, exit) {
        ("completed", e) => e.is_none_or(|e| e == 0),
        ("exited", Some(e)) => e == 0,
        ("failed", _) => false,
        _ => return None,
    };
    if started.get("test").and_then(Value::as_bool) == Some(true) {
        let words = shell::expand(command).into_iter().next().map(|s| s.words).unwrap_or_default();
        let program = shell::split_program(&words).map(|(p, _)| p.to_string());
        return Some(Fact::new(ty::TEST_RAN, command, json!({"program": program, "job": ended.subject})).outcome(ok));
    }
    let script = started.get("script").and_then(Value::as_str)?;
    let passed = ended.data.get("summary").and_then(Value::as_bool)?;
    let data = json!({"program": script, "via": "summary", "job": ended.subject});
    Some(Fact::new(ty::TEST_RAN, command, data).outcome(ok && passed))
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
                .map(|id| {
                    let exit = ["exitCode", "exit_code"].iter().find_map(|k| task.get(*k).and_then(Value::as_i64));
                    let text = ["output", "stdout", "stderr"].map(|k| task.get(k).and_then(Value::as_str).unwrap_or(""));
                    let summary = runner_summary(&text.join("\n"));
                    Fact::new(ty::JOB_ENDED, id, json!({"how": status, "exit": exit, "summary": summary})).outcome(true)
                })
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
                if let Some(b) = branch {
                    out.push(Fact::new(ty::GIT_PUSH, b, json!({"refs": refs, "repo": repo, "dir": dir})).outcome(true));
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

/// The script a command runs (`./x.sh`, `/path/x.sh`, `bash x.sh`, `sh -e x.sh`). A program that only reads a log
/// back (`cat`, `grep`, `tail`) is no script, so its output never counts, and neither does a shell that only parses
/// the script (`bash -n`).
fn script_run(cmd: &[String]) -> Option<String> {
    let (prog, args) = shell::split_program(cmd)?;
    let head = shell::program(cmd).first()?;
    if head.ends_with(".sh") && head.contains('/') {
        return Some(prog.to_string());
    }
    if ["bash", "sh", "zsh", "dash", "ksh"].contains(&prog) {
        let flags: Vec<&String> = args.iter().take_while(|a| a.starts_with('-')).collect();
        if flags.iter().any(|f| !f.starts_with("--") && f.contains('n')) {
            return None;
        }
        let script = args.iter().find(|a| !a.starts_with('-'))?;
        return script.ends_with(".sh").then(|| shell::basename(script).to_string());
    }
    None
}

/// The script a Bash line runs when a runner's summary in its output can only be the script's: the line is the script
/// alone, or the script piped into output filters (`| tail -40`), each reading the pipe and no file (review of #9
/// round 2, S3: `script; tee < old.log` prints an old summary). A script run under `loom lock run <domain> --` is
/// that script (S10).
fn summary_script(command: &str) -> Option<String> {
    let line = shell::pipeline(command)?;
    let (first, filters) = line.split_first()?;
    let reads_a_file = |c: &[String]| c.iter().skip(1).any(|w| w.trim_start_matches(|ch: char| ch.is_ascii_digit()).starts_with('<'));
    if !filters.iter().all(|c| is_filter(c) && !reads_a_file(c)) {
        return None;
    }
    script_run(shell::lock_wrapped(first).map_or(first.as_slice(), |(_, inner)| inner))
}

/// A command that only passes on the output piped into it: `tail` or `head` with no file, `tee`, or `grep` with
/// just its pattern. A bare file descriptor is no command either: the splitter cuts `2>&1` at its `&`.
fn is_filter(cmd: &[String]) -> bool {
    if let [fd] = cmd
        && !fd.is_empty()
        && fd.bytes().all(|b| b.is_ascii_digit())
    {
        return true;
    }
    let Some((prog, args)) = shell::split_program(cmd) else { return false };
    let operands = args.iter().filter(|a| !a.starts_with('-') && a.parse::<i64>().is_err()).count();
    match prog {
        "tail" | "head" => operands == 0,
        "tee" => true,
        "grep" | "egrep" | "rg" => operands <= 1,
        _ => false,
    }
}

/// What a test runner's summary in `output` says: `Some(true)` when it reports passing tests and no failure,
/// `Some(false)` when any summary reports a failure, `None` when there is no runner summary. Read: cargo's
/// `test result:`, go's `ok`/`FAIL` package lines, pytest's `N passed`/`N failed`, jest's and vitest's `Tests:` line,
/// XCTest's and Swift Testing's, and dotnet's.
pub fn runner_summary(output: &str) -> Option<bool> {
    let (mut pass, mut fail) = (false, false);
    // `N <word>` with N above zero in one of the line's comma, bar or bracket separated parts.
    let count_before = |l: &str, word: &str| {
        l.split([',', '|', '(', '=']).any(|part| {
            let w: Vec<&str> = part.split_whitespace().collect();
            w.windows(2).any(|p| {
                p[1].trim_end_matches([',', '.', ')']) == word && p[0].parse::<u64>().is_ok_and(|n| n > 0)
            })
        })
    };
    for line in output.lines() {
        let l = line.trim();
        let lower = l.to_ascii_lowercase();
        if let Some(rest) = l.strip_prefix("test result: ") {
            if rest.starts_with("ok.") {
                pass = true;
            } else if rest.starts_with("FAILED.") {
                fail = true;
            }
            continue;
        }
        // go test: `ok  \tpkg\t0.12s` (or `(cached)`), `FAIL\tpkg\t0.1s` and a bare `FAIL`.
        let words: Vec<&str> = l.split_whitespace().collect();
        let go_time = |w: Option<&&str>| {
            w.is_some_and(|w| *w == "(cached)" || w.strip_suffix('s').is_some_and(|n| n.parse::<f64>().is_ok()))
        };
        if words.first() == Some(&"ok") && words.len() >= 3 && go_time(words.get(2)) {
            pass = true;
            continue;
        }
        if l == "FAIL" || (words.first() == Some(&"FAIL") && words.len() >= 3 && go_time(words.get(2))) {
            fail = true;
            continue;
        }
        // jest `Tests:       1 failed, 3 passed, 4 total`; vitest `Tests  3 passed (3)`.
        if l.starts_with("Tests:") || l.starts_with("Tests ") {
            fail |= count_before(&lower, "failed");
            pass |= count_before(&lower, "passed");
            continue;
        }
        // XCTest `Executed 12 tests, with 0 failures`; Swift Testing `Test run with 5 tests passed` / `... failed`.
        if l.starts_with("Executed ") && lower.contains(" test") && lower.contains("with ") {
            if count_before(&lower, "failures") || count_before(&lower, "failure") {
                fail = true;
            } else if lower.contains("with 0 failures") {
                pass = true;
            }
            continue;
        }
        if lower.contains("test run with ") {
            fail |= lower.contains(" failed");
            pass |= lower.contains(" passed");
            continue;
        }
        // dotnet `Passed!  - Failed:     0, Passed:    12, ...` / `Failed!  - Failed:     1, ...`;
        // `Test summary: total: 4, failed: 0, succeeded: 4`.
        if l.starts_with("Passed!") {
            pass = true;
            continue;
        }
        if l.starts_with("Failed!") {
            fail = true;
            continue;
        }
        if let Some(rest) = lower.strip_prefix("test summary:") {
            let failed = rest
                .split(',')
                .find_map(|p| p.trim().strip_prefix("failed:").map(|n| n.trim().parse::<u64>().unwrap_or(1)));
            match failed {
                Some(0) => pass = true,
                Some(_) => fail = true,
                None => {}
            }
            continue;
        }
        // pytest `===== 3 passed, 1 skipped in 0.12s =====` / `1 failed, 2 passed`.
        let pytest_words = [" passed", " failed", " error"].iter().any(|w| lower.contains(w));
        if l.starts_with('=') && l.ends_with('=') && pytest_words {
            let inner = lower.trim_matches('=').trim();
            fail |= count_before(inner, "failed") || count_before(inner, "error") || count_before(inner, "errors");
            pass |= count_before(inner, "passed");
        }
    }
    if fail {
        Some(false)
    } else if pass {
        Some(true)
    } else {
        None
    }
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

/// The remote refs a push updated: the name after `->` on each of git's ref lines (`  a1..b2  x -> x`,
/// ` * [new branch]  x -> x`, ` + a1...b2 x -> x (forced update)`), not any text with an arrow in it.
fn pushed_refs(output: &str) -> Vec<String> {
    let ref_line = |l: &str| {
        let first = l.split_whitespace().next().unwrap_or("");
        l.starts_with(' ') && (first.contains("..") || matches!(first, "*" | "+" | "-" | "!" | "="))
    };
    output
        .lines()
        .filter(|l| ref_line(l))
        .filter_map(|l| l.split_once(" -> ").map(|(_, to)| to.split_whitespace().next().unwrap_or("").to_string()))
        .filter(|r| !r.is_empty())
        .collect()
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
    }

    fn call(tool: &str, input: Value, response: Value) -> Vec<Fact> {
        let cfg = Config::parse(TEST_CONFIG, "test").unwrap();
        facts(&cfg, &Call { tool, input: &input, response: &response, failure: None, cwd: Some("/repo") })
    }

    /// CER-856: a test command sent to the background is no passing run at its launch; its read-back is.
    #[test]
    fn a_background_test_run_passes_or_fails_when_it_is_read_back_finished() {
        let launched = call(
            "Bash",
            json!({"command": "cargo test -p loom", "run_in_background": true}),
            json!({"backgroundTaskId": "b7x"}),
        );
        assert_eq!(kinds(&launched), ["tool.bash", "job.started"], "no test.ran at the launch");
        assert_eq!(launched[1].data["test"], json!(true));
        assert_eq!(launched[1].data["command"], json!("cargo test -p loom"));
        let quiet =
            call("Bash", json!({"command": "sleep 60", "run_in_background": true}), json!({"backgroundTaskId": "b8"}));
        assert_eq!(quiet[1].data.get("test"), None, "a job that runs no tests is not marked");
        let no_id = call("Bash", json!({"command": "cargo test", "run_in_background": true}), json!({}));
        assert_eq!(kinds(&no_id), ["tool.bash"], "backgrounded without an id: still no run");

        let read = |task: Value| call("TaskOutput", json!({"task_id": "b7x"}), json!({"task": task}));
        let done = read(json!({"status": "completed", "exitCode": 0}));
        let ran = job_test_ran(&launched[1].data, &done[0]).expect("a finished test job is a run");
        assert_eq!((ran.kind, ran.subject.as_str(), ran.outcome), ("test.ran", "cargo test -p loom", Some("ok")));
        assert_eq!(ran.data["job"], json!("b7x"));
        let failed = read(json!({"status": "failed", "exitCode": 101}));
        assert_eq!(job_test_ran(&launched[1].data, &failed[0]).unwrap().outcome, Some("fail"));
        let nonzero = read(json!({"status": "completed", "exitCode": 1}));
        assert_eq!(job_test_ran(&launched[1].data, &nonzero[0]).unwrap().outcome, Some("fail"));
        let killed = read(json!({"status": "killed"}));
        assert!(job_test_ran(&launched[1].data, &killed[0]).is_none(), "a stopped job proves nothing");
        let running = read(json!({"status": "running"}));
        assert!(running.is_empty(), "a job still running ends nothing");
        let old = call("BashOutput", json!({"bash_id": "b7x"}), json!({"status": "completed", "exitCode": 0}));
        assert_eq!(job_test_ran(&launched[1].data, &old[0]).unwrap().outcome, Some("ok"), "the older BashOutput");
        let no_code = call("BashOutput", json!({"bash_id": "b7x"}), json!({"status": "exited"}));
        assert!(job_test_ran(&launched[1].data, &no_code[0]).is_none(), "an exit with no code proves nothing");
        assert!(job_test_ran(&quiet[1].data, &done[0]).is_none());
    }

    /// A script sent to the background is known as a test run by the runner's summary its read-back shows.
    #[test]
    fn a_background_script_counts_by_the_summary_it_ends_with() {
        let launched =
            call("Bash", json!({"command": "bash scripts/check.sh", "run_in_background": true}), json!({"bash_id": "s1"}));
        assert_eq!(launched[1].data["script"], json!("check.sh"));
        let read = |task: Value| call("TaskOutput", json!({"task_id": "s1"}), json!({"task": task}));
        let passed = read(json!({"status": "completed", "exitCode": 0, "output": "test result: ok. 8 passed; 0 failed"}));
        let ran = job_test_ran(&launched[1].data, &passed[0]).expect("a script job with a summary is a run");
        assert_eq!((ran.subject.as_str(), ran.outcome), ("bash scripts/check.sh", Some("ok")));
        let failed = read(json!({"status": "completed", "exitCode": 0, "output": "test result: FAILED. 1 passed; 1 failed"}));
        assert_eq!(job_test_ran(&launched[1].data, &failed[0]).unwrap().outcome, Some("fail"));
        let quiet = read(json!({"status": "completed", "exitCode": 0, "output": "deployed"}));
        assert!(job_test_ran(&launched[1].data, &quiet[0]).is_none(), "no summary, no run");
    }

    #[test]
    fn test_runners_of_more_languages_count() {
        for cmd in [
            "swift test",
            "dotnet test Loom.Core.Tests",
            "xcodebuild test -scheme Loom",
            "xcodebuild -scheme Loom test",
            "deno test",
            "ctest --output-on-failure",
            "rspec spec/a_spec.rb",
            "bundle exec rspec",
            "mix test",
            "npm run test",
            "pnpm run test -- --watch=false",
            "yarn run test",
            "bun run test",
            "python -m pytest -q",
            "python3 -m pytest",
            "uv run pytest",
            "npx vitest run",
        ] {
            assert_eq!(kinds(&bash(cmd, "", None)), ["tool.bash", "test.ran"], "{cmd}");
        }
        assert_eq!(kinds(&bash("npm run build", "", None)), ["tool.bash"]);
        assert_eq!(kinds(&bash("python -m http.server", "", None)), ["tool.bash"]);
    }

    #[test]
    fn a_script_that_runs_the_tests_counts_by_its_runners_summary() {
        let cargo = "running 8 tests\ntest a ... ok\ntest result: ok. 8 passed; 0 failed; 0 ignored\n";
        let scripts =
            ["./t.sh cer-1 log", "/tmp/s/t.sh x", "bash scripts/check.sh", "sh -e ci/test-all.sh", "scripts/t.sh"];
        for cmd in scripts {
            let f = bash(cmd, cargo, None);
            assert_eq!(kinds(&f), ["tool.bash", "test.ran"], "{cmd}");
            assert_eq!(f[1].outcome, Some("ok"), "{cmd}");
        }
        let failed = bash("./t.sh", "test result: ok. 3 passed\ntest result: FAILED. 1 passed; 2 failed\n", None);
        assert_eq!(failed[1].outcome, Some("fail"), "any failing summary fails the run");
        let exit = bash("./t.sh", cargo, Some("Exit code 1"));
        assert_eq!(exit[1].outcome, Some("fail"), "a failing exit fails it");
        for reader in ["cat run.log", "grep 'test result' run.log", "tail -5 run.log", "bash -c 'cat run.log'"] {
            assert_eq!(kinds(&bash(reader, cargo, None)), ["tool.bash"], "reading a log back is no run: {reader}");
        }
        assert_eq!(kinds(&bash("./deploy.sh", "deployed\n", None)), ["tool.bash"], "no summary, no run");
        for line in ["bash -n hooks/loom-hook.sh && cat old-test.log", "./t.sh; cat yesterday.log", "sh -n ci/test-all.sh"]
        {
            assert_eq!(kinds(&bash(line, cargo, None)), ["tool.bash"], "the summary isn't the script's: {line}");
        }
        for line in ["./t.sh 2>&1 | tail -40", "bash scripts/check.sh | grep 'test result'", "./t.sh | tee run.log"] {
            assert_eq!(kinds(&bash(line, cargo, None)), ["tool.bash", "test.ran"], "a filtered script run: {line}");
        }
        assert_eq!(kinds(&bash("echo ok", cargo, None)), ["tool.bash"], "not a script");
        // Review of #9 round 2, S3: a filter counts only reading the script's pipe, never a file.
        for line in ["bash scripts/check.sh; tee < old-test.log", "./t.sh | tee <old.log", "./t.sh && tail -5", "./t.sh & tail -5"] {
            assert_eq!(kinds(&bash(line, cargo, None)), ["tool.bash"], "the summary may be an old log's: {line}");
        }
        // S10: a script run under `loom lock run <domain> --` is that script.
        for line in ["loom lock run heavy -- ./scripts/check.sh", "loom lock run heavy -- bash scripts/check.sh 2>&1 | tail -20"] {
            let f = bash(line, cargo, None);
            assert_eq!(f.iter().filter(|f| f.kind == "test.ran").count(), 1, "the locked script's run: {line}: {:?}", kinds(&f));
        }
    }

    #[test]
    fn runner_summaries_of_each_runner() {
        let cases: &[(&str, Option<bool>)] = &[
            ("test result: ok. 3 passed; 0 failed", Some(true)),
            ("test result: FAILED. 2 passed; 1 failed", Some(false)),
            ("ok  \tgithub.com/acme/api/billing\t0.412s", Some(true)),
            ("ok  \tgithub.com/acme/api/billing\t(cached)", Some(true)),
            ("--- FAIL: TestX (0.00s)\nFAIL\tgithub.com/acme/api\t0.1s\nFAIL", Some(false)),
            ("===== 12 passed, 1 skipped in 0.31s =====", Some(true)),
            ("===== 1 failed, 11 passed in 0.31s =====", Some(false)),
            ("===== 2 errors in 0.1s =====", Some(false)),
            ("Tests:       4 passed, 4 total", Some(true)),
            ("Tests:       1 failed, 3 passed, 4 total", Some(false)),
            ("      Tests  3 passed (3)", Some(true)),
            ("      Tests  1 failed | 2 passed (3)", Some(false)),
            ("Executed 12 tests, with 0 failures (0 unexpected) in 0.5 seconds", Some(true)),
            ("Executed 12 tests, with 2 failures (0 unexpected) in 0.5 seconds", Some(false)),
            ("✔ Test run with 5 tests passed after 0.01 seconds.", Some(true)),
            ("✘ Test run with 5 tests failed after 0.01 seconds with 1 issue.", Some(false)),
            ("Passed!  - Failed:     0, Passed:    12, Skipped:     0, Total:    12", Some(true)),
            ("Failed!  - Failed:     1, Passed:    11, Skipped:     0, Total:    12", Some(false)),
            ("Test summary: total: 4, failed: 0, succeeded: 4, skipped: 0", Some(true)),
            ("Test summary: total: 4, failed: 1, succeeded: 3, skipped: 0", Some(false)),
            ("all good, ok\nbuilt in 3s", None),
            ("Tests: none found", None),
            ("ok then", None),
        ];
        for (out, want) in cases {
            assert_eq!(runner_summary(out), *want, "{out}");
        }
    }
}
