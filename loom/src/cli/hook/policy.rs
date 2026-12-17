//! PreToolUse for Bash: what is denied, and the attribution prefix for `loom` calls.

use super::paths::Paths;
use super::shell::{self, PrRef, Simple};
use crate::config::Config;

const PR_WRITES: &[&str] = &["comment", "review", "close", "edit", "reopen", "ready", "update-branch"];
const ISSUE_WRITES: &[&str] = &["comment", "close", "edit", "reopen"];
const VAR_SETTERS: &[&str] = &["export", "unset", "declare", "typeset", "readonly", "local"];
/// The variables loom reads to attribute a call, or to pick its database and config: only these are guarded, other
/// `LOOM_*` variables (a test's `LOOM_BIN`, `LOOM_E2E_PORT`) are anyone's.
const ATTRIBUTION_VARS: &[&str] =
    &["LOOM_SESSION", "LOOM_AGENT", "LOOM_ACTOR", "LOOM_RUN", "LOOM_OWNER_PROOF", "LOOM_HOOKS", "LOOM_TOKEN_STORE"];
const LOOM_DB: &str = "LOOM_DB";
const LOOM_CONFIG: &str = "LOOM_CONFIG";
const LOOM_NOW: &str = "LOOM_NOW";
/// Programs that only read the files they name, so naming loom's directories is fine: `sed` and `awk` unless in
/// place, `find` unless it deletes, runs or writes (`writes_in_place`).
const READERS: &[&str] = &[
    "ls",
    "cat",
    "head",
    "tail",
    "less",
    "more",
    "bat",
    "grep",
    "egrep",
    "fgrep",
    "rg",
    "ag",
    "find",
    "fd",
    "stat",
    "file",
    "wc",
    "du",
    "tree",
    "diff",
    "cmp",
    "jq",
    "yq",
    "sed",
    "awk",
    "gawk",
    "strings",
    "od",
    "xxd",
    "hexdump",
    "md5",
    "md5sum",
    "shasum",
    "sha256sum",
    "realpath",
    "readlink",
    "test",
    "[",
    "echo",
    "printf",
    "basename",
    "dirname",
    "column",
    "cut",
    "nl",
    "eza",
    "exa",
];
/// Programs that read every path they name but the last (or `-t DIR`), where they write.
const COPIERS: &[&str] = &["cp", "rsync", "scp"];
const FIND_WRITES: &[&str] =
    &["-delete", "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0", "-fprintf", "-fls"];
/// The service of every item of loom's own secrets (`system_store::SERVICE`); each account starts with the
/// database path.
const KEYCHAIN_SERVICE: &str = crate::system_store::SERVICE;
/// `loom serve`'s default port (WI-3): the board acts as the owner.
const SERVE_PORT: &str = "7878";
const LOOPBACK: &[&str] = &["localhost", "::1", "0.0.0.0"];
const NET_TOOLS: &[&str] =
    &["curl", "wget", "nc", "ncat", "netcat", "telnet", "socat", "websocat", "http", "https", "xh", "httpie"];

/// Who wrote a PR, when it can be told: whether it is the self actor's, and the author; `None` when unknown.
pub trait Authors {
    fn is_mine(&self, pr: &PrRef) -> Option<(bool, String)>;

    fn has_review_grant(&self, _pr: &PrRef) -> bool {
        false
    }
}

/// The reason to deny `command`, or `None`. Only a positive match denies.
pub fn deny(cfg: &Config, command: &str, authors: &dyn Authors, paths: &Paths, cwd: &str) -> Option<String> {
    let simples = shell::expand(command);
    if let Some(var) = loom_env_write(&simples, paths, cwd) {
        return Some(format!(
            "Commands may not set, unset or export loom's attribution or location variables or an agent runtime's \
             session markers ({var} here): loom works out who runs each call itself. Run `loom` without it. A loom \
             built from source (not the installed `loom`) may take `LOOM_DB` in a temporary folder, and `LOOM_CONFIG` \
             there beside it: `LOOM_DB=/tmp/x/loom.db LOOM_CONFIG=/tmp/x/loom.toml ./target/debug/loom ...`. \
             `LOOM_NOW` pins the clock of whatever database loom opens, so tests set it inside a test script. `loom \
             doctor` shows which binary, settings folder and database a session uses."
        ));
    }
    if simples.iter().any(|s| reads_the_keychain_item(&s.words)) {
        return Some(
            "That reads the Keychain or the Secret Service, where loom keeps its secrets (the board's token acts as \
             the owner). Agents act through `loom` commands; the owner answers on the board."
                .to_string(),
        );
    }
    if let Some(reason) = data_dir_use(&simples, paths, cwd) {
        return Some(reason.to_string());
    }
    if simples.iter().any(|s| reaches_the_board(&s.words)) {
        return Some(
            "That reaches loom's web board, which acts as the owner (its port). Agents act through `loom` commands; \
             the owner answers on the board. `loom health` lists what listens on which port, and `loom bench board \
             --db <file>` times the board's reads on a scratch database."
                .to_string(),
        );
    }
    if simples.iter().any(|s| runs_a_hook(&s.words)) {
        return Some(
            "loom's hook handlers are run by Claude Code, not by agents: what they record (an owner's answer in the \
             terminal, a tool call) must come from the harness. Use the `loom` command for what you want to record."
                .to_string(),
        );
    }
    if simples.iter().any(|s| writes_loom_db(&s.words, &paths.db_file)) {
        return Some(
            "Write to loom only through `loom`: `loom db query \"select ...\"` reads its database, `loom db backup <file>` \
             copies it."
                .to_string(),
        );
    }
    if let Some(project) = simples.iter().find_map(|s| acli_creates_in(cfg, &s.words, cwd)) {
        return Some(jira_by_hand(&project));
    }
    for simple in &simples {
        if let Some(reason) = deny_simple(cfg, simple, command) {
            return Some(reason);
        }
    }
    for simple in &simples {
        let Some((what, pr, review)) = pr_write(&simple.words) else { continue };
        if review && authors.has_review_grant(&pr) {
            continue;
        }
        if let Some((false, who)) = authors.is_mine(&pr) {
            if matches!(what.as_str(), "gh pr review" | "gh pr comment") && authors.has_review_grant(&pr) {
                return Some(granted_review_form(&what, &pr));
            }
            return Some(teammates_pr(&what, &pr, &who));
        }
    }
    None
}

/// Why a write to a teammate's PR is refused, and the exact request that would allow it: for a review or comment,
/// the owner's review grant; for anything else, working as that teammate.
fn teammates_pr(what: &str, pr: &PrRef, who: &str) -> String {
    let target = format!(
        "{}#{}",
        pr.repo.as_deref().unwrap_or("owner/repo"),
        pr.number.map_or_else(|| "N".to_string(), |n| n.to_string())
    );
    if matches!(what, "gh pr review" | "gh pr comment") {
        return format!(
            "That PR is {who}'s, not yours: loom refuses `{what}` on other authors' PRs without the owner's review \
             grant. Ask for it: `loom decide ask \"Review grant for {target}, {who}'s PR\" \"May this session review \
             and comment on {target}?\" \"the review of {target}\" --situation \"<why this session reviews it>\" \
             --option Approve --does \"this session may post reviews and comments on {target}\" --option No --does \
             \"the PR stays {who}'s alone\"`; once it is approved the owner runs `loom decide scope D-n --who <this \
             session's name> --pr-review {target}`. A `Kind: reviewer` subagent started for the item this PR delivers \
             needs no grant."
        );
    }
    format!(
        "That PR is {who}'s, not yours: loom refuses `{what}` on other authors' PRs. Only the owner can let this \
         session work as {who}: ask with `loom decide ask \"Work as {who} on {target}\" \"May this session act as \
         {who} on their PRs?\" \"<what it unblocks>\" --situation \"<the situation now>\" --option Approve --does \
         \"the owner runs loom session work-as <this session's name> {who}\" --option No --does \"the PR stays \
         {who}'s\"`."
    )
}

/// CER-599 review N4: the session may review this PR, but the command's form is not one loom can trust.
fn granted_review_form(what: &str, pr: &PrRef) -> String {
    let repo = pr.repo.as_deref().unwrap_or("owner/repo");
    let n = pr.number.map_or_else(|| "N".to_string(), |n| n.to_string());
    format!(
        "This session may review that PR, but loom takes `{what}` under the grant only when the command names \
         github.com itself and adds just a body or a verdict: `{what} https://github.com/{repo}/pull/{n} ...` or \
         `{what} {n} -R github.com/{repo} ...`, with -b/--body, -F/--body-file or (for review) \
         --approve/--comment/--request-changes. A bare `-R {repo}` can be sent to another host by GH_HOST, and \
         --edit-last, --delete-last, --web and --editor are not covered. No need to ask the owner again."
    )
}

/// CER-511: why a hand-made card in loom's Jira project is refused, and the loom way to make one.
pub fn jira_by_hand(project: &str) -> String {
    format!(
        "Cards in the Jira project {project} come from loom, so they carry its labels, dates, people, epic and status; \
         a card made by hand is bare and nothing keeps it current. A new item gets its card in one step: `loom work \
         new \"...\" --repo R --type T --jira [--jira-parent <EPIC-KEY>]`; an existing one (`loom work find \"...\"`) \
         with `loom work jira mark <ID> [--parent <EPIC-KEY>]`, then `loom sync jira`."
    )
}

/// The configured Jira project, when a tool call (the Atlassian MCP `createJiraIssue`) would create an issue in it. A
/// `cloudId` that names a site (a host name, not an opaque id) must be `[jira] site` too.
pub fn jira_tool_creates_in(cfg: &Config, tool: &str, input: &serde_json::Value) -> Option<String> {
    let project = input.get("projectKey").and_then(serde_json::Value::as_str)?;
    let host = |s: &str| s.trim().trim_start_matches("https://").trim_end_matches('/').to_ascii_lowercase();
    let other_site = input
        .get("cloudId")
        .and_then(serde_json::Value::as_str)
        .filter(|c| c.contains('.') && !cfg.jira.site.is_empty())
        .is_some_and(|c| host(c) != host(&cfg.jira.site));
    (tool.ends_with("__createJiraIssue") && !other_site && is_loom_project(cfg, project))
        .then(|| cfg.jira.project.clone())
}

/// A `--from-json` file larger than this is not read: a work item definition is small.
const FROM_JSON_MAX: u64 = 256 * 1024;

fn is_loom_project(cfg: &Config, project: &str) -> bool {
    !cfg.jira.project.is_empty() && project.trim().eq_ignore_ascii_case(&cfg.jira.project)
}

/// The configured Jira project, when `acli jira workitem create` names it: `--project`/`-p`, or the `projectKey` of
/// its `--from-json` file.
fn acli_creates_in(cfg: &Config, cmd: &[String], cwd: &str) -> Option<String> {
    let (prog, args) = shell::split_program(cmd)?;
    if prog != "acli" || args.iter().take(3).map(String::as_str).ne(["jira", "workitem", "create"]) {
        return None;
    }
    let value = |names: &[&str]| {
        args.iter().enumerate().find_map(|(i, a)| {
            names.iter().find_map(|n| match a.strip_prefix(n) {
                Some("") => args.get(i + 1).cloned(),
                Some(v) => v.strip_prefix('=').map(str::to_string),
                None => None,
            })
        })
    };
    let project = value(&["--project", "-p"]).or_else(|| {
        let file = value(&["--from-json"])?;
        let path = std::path::Path::new(cwd).join(file);
        std::fs::metadata(&path).ok().filter(|m| m.is_file() && m.len() <= FROM_JSON_MAX)?;
        let text = std::fs::read_to_string(&path).ok()?;
        let v: serde_json::Value = serde_json::from_str(&text).ok()?;
        v.get("projectKey").and_then(serde_json::Value::as_str).map(str::to_string)
    })?;
    is_loom_project(cfg, &project).then(|| cfg.jira.project.clone())
}

/// A name loom reads to attribute a call, pick its database or config, or pin its clock (`LOOM_NOW`, which moves a
/// grant's expiry on whatever database it opens), a runtime's session marker, or one whose target is computed (`$v`,
/// `$(…)`) and so can't be known.
fn is_protected(name: &str) -> bool {
    ATTRIBUTION_VARS.contains(&name)
        || name == LOOM_DB
        || name == LOOM_CONFIG
        || name == LOOM_NOW
        || crate::domain::runtime::session_markers().any(|m| m == name)
        || name.contains(['$', '`'])
}

/// A protected variable (`is_protected`) that a command sets, unsets, exports or declares where the shell does so (a
/// leading `NAME=` word, `env NAME=`, `env -u`, `env -i`, export, unset, declare, …), in any command it runs, `bash
/// -c` scripts included; text inside other words (a commit message, a grep pattern) is not one. `LOOM_DB` set to a
/// file in a temporary folder is allowed when nothing in the line runs the installed `loom`, and `LOOM_CONFIG` so
/// too beside such a `LOOM_DB` (a config alone could name the real database). `LOOM_NOW` is refused in any line
/// (D-1646's tripwire): loom honours it on whichever database it opens.
fn loom_env_write(simples: &[Simple], paths: &Paths, cwd: &str) -> Option<String> {
    // HOME and XDG_CONFIG_HOME pick loom's config and database: a line that runs loom or merge-when-green may not
    // change them.
    let runs_loom = simples.iter().any(|s| {
        shell::prefix(&s.words)
            .program
            .first()
            .is_some_and(|p| matches!(shell::basename(p), "loom" | "loom.sh" | "loom-hook.sh" | "merge-when-green.sh"))
    });
    let runs_installed = simples.iter().any(|s| {
        shell::prefix(&s.words).program.first().is_some_and(|p| {
            matches!(shell::basename(p), "loom.sh" | "loom-hook.sh" | "merge-when-green.sh")
                || paths.is_installed_loom(cwd, p)
        })
    });
    let mut writes: Vec<(&str, Option<&str>)> = Vec::new();
    for simple in simples {
        let p = shell::prefix(&simple.words);
        if p.clears_env {
            return Some("env -i".to_string());
        }
        writes.extend(p.assigned.iter().copied());
        writes.extend(p.unset.iter().map(|n| (*n, None)));
        let Some((prog, args)) = p.program.split_first() else { continue };
        if VAR_SETTERS.contains(&shell::basename(prog)) {
            writes.extend(args.iter().filter(|a| !a.starts_with('-')).map(|a| shell::assignment(a)));
        }
    }
    let scratch = |value: Option<&str>| !runs_installed && value.is_some_and(|v| paths.is_scratch(cwd, v));
    let scratch_db = writes.iter().any(|(n, v)| *n == LOOM_DB && scratch(*v));
    writes
        .iter()
        .find(|(name, value)| {
            let allowed = match *name {
                LOOM_DB => scratch(*value),
                LOOM_CONFIG => scratch(*value) && scratch_db,
                _ => false,
            };
            let loom_home = runs_loom && matches!(*name, "HOME" | "XDG_CONFIG_HOME");
            (is_protected(name) || loom_home) && !allowed
        })
        .map(|(name, _)| name.to_string())
}

pub const DATA_DIR_DENIED: &str = "That writes to loom's data directory or its user config directory, which sets \
     who the owner is. This check is a tripwire that steers agents to loom's own commands, not a security \
     boundary: loom's secrets live in the system's credential store. Reading them is fine (ls, cat, grep, find, \
     head, the Read tool); changes go through `loom`: `loom db query \"select ...\"` reads loom.db, `loom db backup <file>` copies it, `loom config show` reads the \
     config (`loom config path` names it and every loom database), `loom doctor` checks the setup, and the owner \
     edits it. A program not known to only read (or `sed -i`, `find -delete`) counts as writing what it names. On \
     Windows a drive-relative path on another drive (`C:x` from D:) counts as reaching them when that drive holds \
     them: the hook can't know that drive's own working directory.";

pub const VAULT_DENIED: &str = "That reads the secrets vault (`vault/` in loom's data directory) or a file a secret \
     falls back to there (`serve.token`, `hub.token`, `team.key`, or a temporary copy of one such as \
     `hub.token.new.*`), or searches a folder that holds them: search a \
     folder inside loom's data directory instead. A granted session runs a command with a secret through `loom \
     secret exec NAME -- <command>`; the owner puts and grants them.";

const WRITE_TOOLS: &[&str] = &["Write", "Edit", "MultiEdit", "NotebookEdit"];

/// Why a file tool call (Read, Grep, Glob, Write, Edit, the notebook tools) is refused, or `None`: a write tool that
/// reaches loom's data or config directory, any that reaches a secret (`Paths::is_secret`), or a Grep, which walks
/// every folder below its own, rooted where it would walk into one. The paths are the file or directory it names,
/// and a Glob pattern or Grep glob taken from that directory (or `cwd`).
pub fn file_tool_denied(tool: &str, input: &serde_json::Value, paths: &Paths, cwd: &str) -> Option<&'static str> {
    let field = |k: &str| input.get(k).and_then(serde_json::Value::as_str);
    let base = field("path").map_or_else(|| cwd.to_string(), |p| paths.resolve(cwd, p));
    let mut targets = vec![base.clone()];
    targets.extend(["file_path", "notebook_path"].iter().filter_map(|k| field(k)).map(|p| paths.resolve(cwd, p)));
    let pattern = if tool == "Glob" { field("pattern") } else { field("glob") };
    targets.extend(pattern.map(|p| paths.resolve(&base, p)));
    if WRITE_TOOLS.contains(&tool) && targets.iter().any(|t| paths.is_guarded(t)) {
        return Some(DATA_DIR_DENIED);
    }
    let walks_in = tool == "Grep" && paths.holds_secrets(&base);
    (walks_in || targets.iter().any(|t| paths.is_secret(t))).then_some(VAULT_DENIED)
}

/// Why a command's use of loom's data or config directory is refused, from the directory it is in at that point
/// (its `cd`s followed): a read of the vault's files (`VAULT_DENIED`), or a write (`DATA_DIR_DENIED`): an output
/// redirection there, a copy into it, or a guarded path named by a program not known to only read. `loom`'s own
/// commands are exempt.
fn data_dir_use(simples: &[Simple], paths: &Paths, cwd: &str) -> Option<&'static str> {
    let mut here = cwd.to_string();
    for simple in simples {
        let Some((prog, args)) = shell::split_program(&simple.words) else { continue };
        if prog == "cd" || prog == "pushd" {
            let to = args.iter().find(|a| !a.starts_with('-')).map_or("~", String::as_str);
            here = paths.resolve(&here, to);
            continue;
        }
        if prog == "loom" {
            continue;
        }
        if simple.words.iter().any(|w| paths.secret_word(&here, w)) {
            return Some(VAULT_DENIED);
        }
        let mut named = false;
        let mut words = simple.words.iter();
        while let Some(w) = words.next() {
            match redirection(w) {
                Some((out, target)) => {
                    let target = if target.is_empty() { words.next().map_or("", String::as_str) } else { target };
                    if out && !target.starts_with('&') && !target.is_empty() && paths.guarded_word(&here, target) {
                        return Some(DATA_DIR_DENIED);
                    }
                }
                None => named |= paths.guarded_word(&here, w),
            }
        }
        if !named {
            continue;
        }
        let writes = if COPIERS.contains(&prog) {
            args.iter().any(|a| a == "--remove-source-files")
                || copy_target(args).is_some_and(|t| paths.guarded_word(&here, t))
        } else {
            !READERS.contains(&prog) || writes_in_place(prog, args)
        };
        if writes {
            return Some(DATA_DIR_DENIED);
        }
    }
    None
}

/// A redirection word: whether it writes (`>`, `>>`, `>|`, `<>`, after an optional fd number) or reads (`<`), and
/// its target when it is in the same word.
fn redirection(word: &str) -> Option<(bool, &str)> {
    let op = word.trim_start_matches(|c: char| c.is_ascii_digit());
    let target = |o: &str| op.strip_prefix(o);
    if let Some(t) = target(">>").or_else(|| target(">|")).or_else(|| target("<>")).or_else(|| target(">")) {
        return Some((true, t));
    }
    target("<").map(|t| (false, t.trim_start_matches('<')))
}

/// Where `cp`, `rsync` or `scp` writes: `-t DIR` / `--target-directory=DIR`, else its last operand.
fn copy_target(args: &[String]) -> Option<&str> {
    if let Some(i) = args.iter().position(|a| a == "-t") {
        return args.get(i + 1).map(String::as_str);
    }
    if let Some(t) = args.iter().find_map(|a| a.strip_prefix("--target-directory=")) {
        return Some(t);
    }
    args.iter().rev().find(|a| !a.starts_with('-')).map(String::as_str)
}

/// A reader that writes after all: `sed -i`/`awk -i inplace` (any short-option cluster with `i`, or `--in-place`),
/// or `find` deleting, running a command or writing a file.
fn writes_in_place(prog: &str, args: &[String]) -> bool {
    match prog {
        "sed" | "awk" | "gawk" => args
            .iter()
            .any(|a| a.starts_with("--in-place") || (a.starts_with('-') && !a.starts_with("--") && a.contains('i'))),
        "find" => args.iter().any(|a| FIND_WRITES.contains(&a.as_str())),
        _ => false,
    }
}

/// `security dump-keychain`, `security -i` (commands from stdin, which can't be read here), or
/// `security find-generic-password` / `find-internet-password` naming loom's item: service or label `loom` (`-s`,
/// `-l`), an account that is loom's database path (`-a`), or any of those given as a variable or `$(…)`.
fn reads_the_keychain_item(cmd: &[String]) -> bool {
    let Some((prog, args)) = shell::split_program(cmd) else { return false };
    if prog == "secret-tool" || prog.ends_with("/secret-tool") {
        return reads_the_secret_service_item(args);
    }
    if prog != "security" {
        return false;
    }
    let mut i = 0;
    while let Some(opt) = args.get(i).filter(|a| a.starts_with('-')) {
        if opt.contains('i') || opt == "-p" {
            return true;
        }
        i += 1;
    }
    let args = &args[i..];
    match args.first().map(String::as_str) {
        Some("dump-keychain") => true,
        Some("find-generic-password" | "find-internet-password") => {
            let value_of = |flag: &str| {
                args.iter().enumerate().find_map(|(i, a)| {
                    if a == flag {
                        args.get(i + 1).map(String::as_str)
                    } else {
                        a.strip_prefix(flag).filter(|v| !v.is_empty())
                    }
                })
            };
            let computed = |v: &str| v.contains(['$', '`']);
            ["-s", "-l"]
                .iter()
                .filter_map(|f| value_of(f))
                .any(|v| v == KEYCHAIN_SERVICE || v == crate::vault::SERVICE || computed(v))
                || value_of("-a").is_some_and(|a| a.contains("loom.db") || computed(a))
        }
        _ => false,
    }
}

/// CER-647: `secret-tool lookup|search` naming loom's item on Linux: attribute `service loom` (or the vault's), an
/// account that is loom's database, or either computed.
fn reads_the_secret_service_item(args: &[String]) -> bool {
    if !matches!(args.first().map(String::as_str), Some("lookup" | "search")) {
        return false;
    }
    let computed = |v: &str| v.contains(['$', '`']);
    args.windows(2).any(|w| {
        (w[0] == "service" && (w[1] == KEYCHAIN_SERVICE || w[1] == crate::vault::SERVICE || computed(&w[1])))
            || (w[0] == "account" && (w[1].contains("loom.db") || computed(&w[1])))
    })
}

/// Talks to `loom serve`'s port on this machine: a network tool given a loopback `host:7878` (any case, any of
/// 127/8) or the host and port as two words, or any command naming `/dev/tcp/<loopback>/7878`.
fn reaches_the_board(cmd: &[String]) -> bool {
    if cmd.iter().any(|w| dev_tcp(w)) {
        return true;
    }
    let Some((prog, args)) = shell::split_program(cmd) else { return false };
    if !NET_TOOLS.contains(&prog) {
        return false;
    }
    args.iter().any(|a| host_port(a)) || (args.iter().any(|a| is_loopback(a)) && args.iter().any(|a| a == SERVE_PORT))
}

fn is_loopback(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let in_127 =
        host == "127" || host.strip_prefix("127.").is_some_and(|r| r.chars().all(|c| c.is_ascii_digit() || c == '.'));
    in_127 || LOOPBACK.contains(&host)
}

/// The port exactly: `7878` then the end, a path, a query or a fragment.
fn is_serve_port(rest: &str) -> bool {
    rest.strip_prefix(SERVE_PORT).is_some_and(|r| r.is_empty() || r.starts_with(['/', '?', '#']))
}

/// `[scheme://]host:7878[/…]`, the host possibly in brackets.
fn host_port(word: &str) -> bool {
    let rest = word.split_once("://").map_or(word, |(_, r)| r);
    let (host, port) = match rest.strip_prefix('[') {
        Some(v6) => match v6.split_once("]:") {
            Some((h, p)) => (h, p),
            None => return false,
        },
        None => match rest.split_once(':') {
            Some((h, p)) if !h.contains('/') => (h, p),
            _ => return false,
        },
    };
    is_loopback(host) && is_serve_port(port)
}

/// bash's `/dev/tcp/<host>/<port>` (also `/dev/udp`), in any word, a redirection's included.
fn dev_tcp(word: &str) -> bool {
    ["/dev/tcp/", "/dev/udp/"].iter().any(|dev| {
        word.find(dev).is_some_and(|at| {
            let mut parts = word[at + dev.len()..].splitn(2, '/');
            let host = parts.next().unwrap_or("");
            parts.next().is_some_and(|port| is_loopback(host) && is_serve_port(port))
        })
    })
}

/// `loom hook <event>`, or the plugin's hook scripts, run by hand.
fn runs_a_hook(cmd: &[String]) -> bool {
    shell::split_program(cmd).is_some_and(|(prog, args)| {
        (prog == "loom" && args.iter().find(|a| !a.starts_with('-')).is_some_and(|a| a == "hook"))
            || ((prog.ends_with("loom.sh") || prog.ends_with("loom-hook.sh"))
                && args.first().is_some_and(|a| a != "--help"))
                && (prog.ends_with("loom-hook.sh") || args.first().is_some_and(|a| a == "hook"))
    })
}

fn writes_loom_db(cmd: &[String], db_file: &str) -> bool {
    shell::split_program(cmd).is_some_and(|(prog, args)| {
        prog == "sqlite3" && args.iter().any(|a| a.contains(db_file)) && !args.iter().any(|a| a == "-readonly")
    })
}

/// A write to a PR: `gh pr <write>`, `gh issue <write>` (a PR number is an issue too), or a `gh api` write to
/// its `pulls/<n>` or `issues/<n>` path.
fn pr_write(cmd: &[String]) -> Option<(String, PrRef, bool)> {
    if let Some((sub, args)) = shell::gh_pr_sub(cmd)
        && PR_WRITES.contains(&sub)
    {
        let what = format!("gh pr {sub}");
        if matches!(sub, "review" | "comment")
            && let Some(pr) = shell::pr_review_ref(sub, &args)
        {
            return Some((what, pr, true));
        }
        return shell::pr_ref(&args).map(|pr| (what, pr, false));
    }
    if let Some((sub, args)) = shell::gh_sub(cmd, "issue")
        && ISSUE_WRITES.contains(&sub)
    {
        return shell::pr_ref(&args).map(|pr| (format!("gh issue {sub}"), pr, false));
    }
    let api = shell::gh_api(cmd).filter(|a| a.writes)?;
    shell::api_pr(&api.path).map(|pr| ("gh api".to_string(), pr, false))
}

/// Why `simple`, one of the commands `line` runs, is refused. A run that needs a domain's lock is shown the whole
/// line as it was written, wrapped so it runs under the lock: `loom lock run <domain> -- sh -c '<line>'`.
fn deny_simple(cfg: &Config, simple: &Simple, line: &str) -> Option<String> {
    let cmd = simple.words.as_slice();
    if shell::lock_wrapped(cmd).is_some() {
        return None;
    }
    if let Some((sub, _)) = shell::gh_sub(cmd, "auth")
        && ["switch", "login", "logout"].contains(&sub)
    {
        return Some(format!(
            "`gh auth {sub}` changes the GitHub account for every session on this machine, so it is the owner's. \
             To work on a teammate's PRs, ask the owner with `loom decide ask`."
        ));
    }
    let api_merge =
        shell::gh_api(cmd).is_some_and(|a| a.writes && a.path.split('?').next().is_some_and(|p| p.ends_with("/merge")));
    if api_merge || shell::gh_pr_sub(cmd).is_some_and(|(sub, _)| sub == "merge") {
        return Some(
            "Raw `gh pr merge` is not allowed: merge with `loom pr merge <owner/repo>#<number>` (loom's \
             merge-when-green.sh, from any folder), which waits for green CI on the current base and checks the gates."
                .to_string(),
        );
    }
    for (name, domain) in &cfg.domain {
        if Some(name) == simple.locked.as_ref() {
            continue;
        }
        if let Some(p) = domain.commands.iter().find(|p| shell::matches_pattern(cmd, p)) {
            let pattern = p.split_whitespace().filter(|w| !w.starts_with('!')).collect::<Vec<_>>().join(" ");
            return Some(format!(
                "`{pattern}` is a {name} run: run the line as `loom lock run {name} -- sh -c {}` so one runs at a \
                 time.",
                shell::quote(line.trim())
            ));
        }
    }
    None
}

/// CER-584: the item a simple command makes the session's own. Review PR #106 r2 A-S2: only the exact shapes that
/// claim when they run, `loom session claim work ID` and `loom run start --work ID [--kind K]` (flags in either
/// order), with `loom` the first word: any other flag, `--help`, `--version`, `--dry-run`, a `help` word, an
/// assignment or wrapper before it, or a path to loom is not counted, so the branch after it is checked.
pub fn claims_item(words: &[String]) -> Option<String> {
    let w: Vec<&str> = words.iter().map(String::as_str).collect();
    let id = |s: &str| {
        let (p, n) = s.split_once('-')?;
        let prefix = !p.is_empty() && p.chars().all(|c| c.is_ascii_alphabetic());
        (prefix && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then(|| s.to_uppercase())
    };
    let kind = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    match w.as_slice() {
        ["loom", "session", "claim", "work", x] => id(x),
        ["loom", "run", "start", "--work", x] => id(x),
        ["loom", "run", "start", "--work", x, "--kind", k] | ["loom", "run", "start", "--kind", k, "--work", x]
            if kind(k) =>
        {
            id(x)
        }
        _ => None,
    }
}

/// The links of `line` when it is nothing but simple commands joined by `&&`, each running only if the ones before
/// it succeeded; None for anything else (`;`, `||`, a pipe, `&`, a newline, a subshell or group, `$(…)` or
/// backticks, a redirection or heredoc, a backslash), where an earlier command may have failed or not run as
/// written.
fn and_chain(line: &str) -> Option<Vec<String>> {
    let chars: Vec<char> = line.trim().chars().collect();
    let mut links = Vec::new();
    let mut cur = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\'' => {
                let end = chars[i + 1..].iter().position(|x| *x == '\'')? + i + 1;
                cur.extend(&chars[i..=end]);
                i = end;
            }
            '"' => {
                let mut j = i + 1;
                while j < chars.len() && chars[j] != '"' {
                    if chars[j] == '\\' || chars[j] == '`' || (chars[j] == '$' && chars.get(j + 1) == Some(&'(')) {
                        return None;
                    }
                    j += 1;
                }
                if j >= chars.len() {
                    return None;
                }
                cur.extend(&chars[i..=j]);
                i = j;
            }
            '&' if chars.get(i + 1) == Some(&'&') => {
                links.push(std::mem::take(&mut cur));
                i += 1;
            }
            ';' | '|' | '&' | '\n' | '(' | ')' | '{' | '}' | '`' | '<' | '>' | '\\' => return None,
            '$' if chars.get(i + 1) == Some(&'(') => return None,
            _ => cur.push(c),
        }
        i += 1;
    }
    links.push(cur);
    links.iter().all(|l| shell::commands(l).len() == 1).then_some(links)
}

/// The branches named for an item that `command` creates (`item_branches`, read from the line as written, `bash -c`
/// scripts included) and the guard must check. Review PR #106 r1 A-S1/A-S2: a claim covers a branch only when it
/// really runs first and succeeds: the line is a plain `&&` chain and a link before the branch's runs loom itself to
/// claim that item. Anything less is checked (fail closed).
pub fn branches_to_check(command: &str, prefix: &str) -> Vec<(String, String)> {
    let branches = item_branches(command, prefix);
    let Some(links) = and_chain(command) else { return branches };
    branches
        .into_iter()
        .filter(|(branch, id)| {
            let made = links.iter().position(|l| item_branches(l, prefix).iter().any(|(b, _)| b == branch));
            let claimed = links
                .iter()
                .position(|l| shell::commands(l).first().and_then(|w| claims_item(w)).as_deref() == Some(id.as_str()));
            !matches!((claimed, made), (Some(c), Some(m)) if c < m)
        })
        .collect()
}

/// Branches a command creates whose name starts with an item id (`cer-12-…` for prefix CER): `git checkout -b`,
/// `git switch -c`, `git branch <new>`, `git worktree add -b <new>`, and `git worktree add <path>` with no commit,
/// which names the branch after the path. Returns (branch, item id).
pub fn item_branches(command: &str, prefix: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let item = |b: &str| -> Option<String> {
        let lower = b.to_lowercase();
        let rest = lower.strip_prefix(&format!("{}-", prefix.to_lowercase()))?;
        let n: String = rest.chars().take_while(char::is_ascii_digit).collect();
        let after = &rest[n.len()..];
        (!n.is_empty() && (after.is_empty() || after.starts_with(['-', '_']))).then(|| format!("{prefix}-{n}"))
    };
    for simple in shell::expand(command) {
        let Some((prog, args)) = shell::split_program(&simple.words) else { continue };
        if prog != "git" {
            continue;
        }
        let args: Vec<&str> = {
            let mut a: Vec<&str> = args.iter().map(String::as_str).collect();
            while a.first().is_some_and(|x| *x == "-C" || x.starts_with("-c")) {
                let skip = if a[0] == "-C" || a[0] == "-c" { 2 } else { 1 };
                a.drain(..skip.min(a.len()));
            }
            a
        };
        let named: Option<String> = match args.as_slice() {
            ["checkout" | "switch", rest @ ..] => {
                rest.windows(2).find(|w| matches!(w[0], "-b" | "-B" | "-c" | "-C")).map(|w| w[1].to_string())
            }
            ["branch", rest @ ..] if !rest.iter().any(|a| a.starts_with('-')) => rest.first().map(|s| s.to_string()),
            ["worktree", "add", rest @ ..] => match rest.windows(2).find(|w| matches!(w[0], "-b" | "-B")) {
                Some(w) => Some(w[1].to_string()),
                None => {
                    let plain: Vec<&&str> = rest.iter().filter(|a| !a.starts_with('-')).collect();
                    match plain.as_slice() {
                        [path] => path.trim_end_matches('/').rsplit('/').next().map(str::to_string),
                        _ => None,
                    }
                }
            },
            _ => None,
        };
        // A local branch for an existing remote one (`git switch -c cer-24-x origin/cer-24-x`) checks out work that
        // is already named, often a teammate's from another tracker: it names nothing new (CER-308).
        let tracks = |b: &str| {
            args.iter().any(|a| {
                let remote =
                    a.strip_prefix("refs/remotes/").unwrap_or(a).strip_suffix(b).and_then(|r| r.strip_suffix('/'));
                remote.is_some_and(|r| !r.is_empty() && !r.contains(['/', '.']))
            })
        };
        if let Some(b) = named
            && !tracks(&b)
            && let Some(id) = item(&b)
        {
            out.push((b, id));
        }
    }
    out
}

/// Whether any simple command runs `loom`.
pub fn calls_loom(command: &str) -> bool {
    shell::expand(command).iter().any(|c| shell::split_program(&c.words).is_some_and(|(p, _)| p == "loom"))
}

/// `command` without the attribution an older hook prefixed (`export LOOM_SESSION='<s>'[ LOOM_AGENT='<a>']; `)
/// when it names this very caller: an agent repeating it sets nothing false, so the guard doesn't refuse it.
pub fn without_own_prefix<'a>(command: &'a str, session: &str, agent: Option<&str>) -> &'a str {
    let mut prefix = format!("export LOOM_SESSION={}", shell::quote(session));
    if let Some(a) = agent {
        prefix.push_str(&format!(" LOOM_AGENT={}", shell::quote(a)));
    }
    prefix.push_str("; ");
    command.strip_prefix(prefix.as_str()).unwrap_or(command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, TEST_CONFIG};

    struct Fixed(Option<bool>);

    impl Authors for Fixed {
        fn is_mine(&self, _: &PrRef) -> Option<(bool, String)> {
            self.0.map(|m| (m, "CyOtherLogin".to_string()))
        }
    }

    fn cfg() -> Config {
        Config::parse(TEST_CONFIG, "test").unwrap()
    }

    fn deny(c: &Config, command: &str, authors: &dyn Authors) -> Option<String> {
        let paths = Paths::new("/Users/me/.local/share/acme", "/Users/me")
            .with_config_dir("/Users/me/.config/loom")
            .with_scratch(&["/tmp"])
            .with_installed(&["/Users/me/.local/bin/loom"]);
        super::deny(c, command, authors, &paths, "/Users/me/Work/acme-engineering")
    }

    /// CER-511: a card made by hand in loom's Jira project is refused with the loom way; other projects pass, and
    /// nothing is refused while no project is configured.
    #[test]
    fn a_hand_made_jira_card_in_looms_project_is_refused() {
        let mut c = cfg();
        let dir = std::env::temp_dir().join(format!("loom-jira-guard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("card.json"), r#"{"projectKey": "eng", "summary": "x"}"#).unwrap();
        let cwd = dir.to_string_lossy().into_owned();
        let paths = Paths::new("/Users/me/.local/share/acme", "/Users/me");
        let check = |c: &Config, cmd: &str| super::deny(c, cmd, &Fixed(None), &paths, &cwd);
        let cmds = [
            "acli jira workitem create --project ENG --type Task --summary x",
            "acli jira workitem create -p ENG -t Task -s x",
            "cd x && acli jira workitem create --project=eng --summary x",
            "acli jira workitem create --from-json card.json",
        ];
        for cmd in cmds {
            assert!(check(&c, cmd).is_none(), "no project configured: {cmd}");
        }
        c.jira.project = "ENG".into();
        for cmd in cmds {
            let why = check(&c, cmd).unwrap_or_default();
            assert!(why.contains("loom work jira mark") && why.contains("loom sync jira"), "{cmd}: {why}");
        }
        for cmd in [
            "acli jira workitem create --project OPS --summary x",
            "acli jira workitem edit --key ENG-1 --summary x",
            "acli jira workitem search --jql 'project = ENG'",
        ] {
            assert!(check(&c, cmd).is_none(), "{cmd}");
        }
        let mcp = |tool: &str, key: &str| jira_tool_creates_in(&c, tool, &serde_json::json!({"projectKey": key}));
        assert_eq!(mcp("mcp__claude_ai_Atlassian__createJiraIssue", "ENG").as_deref(), Some("ENG"));
        assert_eq!(mcp("mcp__atlassian__createJiraIssue", "eng").as_deref(), Some("ENG"));
        assert_eq!(mcp("mcp__claude_ai_Atlassian__createJiraIssue", "OPS"), None);
        assert_eq!(mcp("mcp__claude_ai_Atlassian__editJiraIssue", "ENG"), None);
        c.jira.site = "acme.example.net".into();
        let at = |cloud: &str| {
            let input = serde_json::json!({"projectKey": "ENG", "cloudId": cloud});
            jira_tool_creates_in(&c, "mcp__claude_ai_Atlassian__createJiraIssue", &input)
        };
        assert!(at("acme.example.net").is_some() && at("https://ACME.example.net/").is_some());
        assert_eq!(at("other.example.net"), None, "another site's project of the same key is not loom's");
        assert!(at("6b1e2f3a-0000-4000-8000-000000000000").is_some(), "an opaque cloud id can't be told apart");
        std::fs::write(dir.join("big.json"), format!(r#"{{"projectKey": "ENG", "pad": "{}"}}"#, "x".repeat(300_000)))
            .unwrap();
        assert!(check(&c, "acli jira workitem create --from-json big.json").is_none(), "a huge file is not read");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn raw_merge_is_denied_and_the_script_is_not() {
        let d = deny(&cfg(), "cd x && gh pr merge 12 --squash", &Fixed(None)).unwrap();
        assert!(d.contains("merge-when-green.sh"));
        assert!(deny(&cfg(), "scripts/merge-when-green.sh acme/w 12", &Fixed(None)).is_none());
        assert!(deny(&cfg(), "git commit -m 'do not gh pr merge'", &Fixed(None)).is_none());
    }

    #[test]
    fn merging_through_the_api_is_denied_like_gh_pr_merge() {
        let c = cfg();
        for cmd in [
            "gh api -X PUT repos/acme/w/pulls/7/merge",
            "gh api --method=PUT /repos/{owner}/{repo}/pulls/7/merge -f merge_method=squash",
            "gh api repos/acme/w/pulls/7/merge -f commit_title=x",
        ] {
            assert!(deny(&c, cmd, &Fixed(Some(true))).unwrap().contains("merge-when-green.sh"), "{cmd}");
        }
        assert!(deny(&c, "gh api repos/acme/w/pulls/7/merge", &Fixed(Some(true))).is_none());
    }

    #[test]
    fn other_writes_to_another_authors_pr() {
        let c = cfg();
        for cmd in [
            "gh issue comment 7 -R acme/w -b nit",
            "gh issue close 7 -R acme/w",
            "gh api -X PATCH repos/acme/w/pulls/7 -f title=x",
            "gh api repos/acme/w/issues/7/comments -f body=nit",
            "gh api --method POST repos/{owner}/{repo}/issues/7/labels -f labels[]=x",
            "gh pr update-branch 7 -R acme/w",
        ] {
            assert!(deny(&c, cmd, &Fixed(Some(false))).unwrap().contains("CyOtherLogin"), "{cmd}");
            assert!(deny(&c, cmd, &Fixed(Some(true))).is_none(), "{cmd} denied on my own PR");
        }
        for cmd in [
            "gh api repos/acme/w/pulls/7",
            "gh api -X GET repos/acme/w/issues/7/comments -f per_page=100",
            "gh issue view 7",
        ] {
            assert!(deny(&c, cmd, &Fixed(Some(false))).is_none(), "{cmd} denied");
        }
    }

    #[test]
    fn heavy_runs_must_hold_the_lock() {
        let c = cfg();
        for cmd in [
            "cargo test -p loom",
            "mvn -pl domains verify",
            "npx playwright test",
            "pnpm -C web build",
            "make -C loom test",
            "mvn -DskipTests=false test",
        ] {
            let d = deny(&c, cmd, &Fixed(None)).unwrap_or_else(|| panic!("{cmd} not denied"));
            assert!(d.contains("loom lock run heavy --"), "{d}");
        }
        for cmd in [
            "loom lock run heavy -- cargo test -p loom",
            "loom lock run heavy --ttl 1h -- mvn verify",
            "mvn -DskipTests install",
            "cargo build",
            "echo cargo test",
        ] {
            assert!(deny(&c, cmd, &Fixed(None)).is_none(), "{cmd} denied");
        }
        assert!(deny(&c, "loom lock run qa -- cargo test", &Fixed(None)).is_some());
    }

    /// The suggested wrap runs the line exactly as written: its redirections, assignments, pipes and quotes intact,
    /// and the guard lets it through.
    #[test]
    fn a_lock_suggestion_runs_the_line_as_written() {
        let c = cfg();
        for line in [
            "PATH=$T:$PATH $T/cargo test -p loom 2>&1 | tail -5",
            "cd loom && CARGO_INCREMENTAL=0 cargo test --features x -- 'a b' > /tmp/log 2>&1",
            "npx playwright test --grep \"o'clock\"",
        ] {
            let why = deny(&c, line, &Fixed(None)).unwrap_or_else(|| panic!("{line} not denied"));
            let wrap = why.split('`').nth(3).unwrap_or_else(|| panic!("no command in {why}"));
            assert!(wrap.starts_with("loom lock run heavy -- sh -c '"), "{wrap}");
            let words = &shell::commands(wrap)[0];
            assert_eq!(words.len(), 8, "{wrap}: {words:?}");
            assert_eq!(words[7], line, "{wrap}");
            assert!(deny(&c, wrap, &Fixed(None)).is_none(), "{wrap} denied");
        }
    }

    struct Granted;

    impl Authors for Granted {
        fn is_mine(&self, _: &PrRef) -> Option<(bool, String)> {
            Some((false, "teammate".to_string()))
        }

        fn has_review_grant(&self, pr: &PrRef) -> bool {
            pr.repo.as_deref() == Some("acme/acme-app")
        }
    }

    #[test]
    fn a_granted_review_in_another_form_is_told_the_form_that_works() {
        let c = cfg();
        assert!(deny(&c, "gh pr review https://github.com/acme/acme-app/pull/7 --approve", &Granted).is_none());
        for cmd in
            ["gh pr review 7 -R acme/acme-app --approve", "gh pr comment 7 -R github.com/acme/acme-app --edit-last"]
        {
            let why = deny(&c, cmd, &Granted).unwrap();
            assert!(why.contains("-R github.com/acme/acme-app") && !why.contains("loom decide ask"), "{cmd}: {why}");
        }
        let edit = deny(&c, "gh pr edit 7 -R acme/acme-app --title x", &Granted).unwrap();
        assert!(edit.contains("loom decide ask"), "{edit}");
        let web = deny(&c, "gh pr review 7 -R acme/acme-web --approve", &Granted).unwrap();
        assert!(web.contains("loom decide ask"), "no grant for that repo: {web}");
    }

    /// CER-629: `-R/--repo` before the subcommand (or the group) is still a write to that PR.
    #[test]
    fn a_repo_flag_before_the_subcommand_gets_the_same_checks() {
        let c = cfg();
        for (normal, early) in [
            ("gh pr comment 7 -R acme/w -b nit", "gh pr -R acme/w comment 7 -b nit"),
            ("gh pr review 7 --repo acme/w --approve", "gh pr --repo acme/w review 7 --approve"),
            ("gh pr comment 7 -R acme/w -b nit", "gh -R acme/w pr comment 7 -b nit"),
            ("gh pr edit 7 --repo=acme/w --title x", "gh pr --repo=acme/w edit 7 --title x"),
            ("gh issue comment 7 -R acme/w -b nit", "gh issue -R acme/w comment 7 -b nit"),
        ] {
            for cmd in [normal, early] {
                assert!(deny(&c, cmd, &Fixed(Some(false))).unwrap().contains("CyOtherLogin"), "{cmd}");
                assert!(deny(&c, cmd, &Fixed(Some(true))).is_none(), "{cmd} denied on my own PR");
            }
        }
        for cmd in
            ["gh pr merge 7 --squash -R acme/w", "gh pr -R acme/w merge 7 --squash", "gh pr --repo acme/w merge 7"]
        {
            assert!(deny(&c, cmd, &Fixed(Some(true))).unwrap().contains("merge-when-green.sh"), "{cmd}");
        }
    }

    #[test]
    fn writes_to_other_authors_prs() {
        let c = cfg();
        let other = "gh pr comment 7 -R acme/w -b 'nit'";
        assert!(deny(&c, other, &Fixed(Some(false))).unwrap().contains("CyOtherLogin"));
        assert!(deny(&c, other, &Fixed(Some(true))).is_none());
        assert!(deny(&c, other, &Fixed(None)).is_none());
        assert!(deny(&c, "gh pr view 7 -R acme/w", &Fixed(Some(false))).is_none());
    }

    /// The refusal names the exact request that allows the write: a review grant for a review or a comment, working
    /// as the teammate for anything else.
    #[test]
    fn a_teammates_pr_refusal_names_the_grant_to_ask_for() {
        let c = cfg();
        let review = deny(&c, "gh pr review 7 -R acme/w --approve", &Fixed(Some(false))).unwrap();
        assert!(review.contains("loom decide ask \"Review grant for acme/w#7"), "{review}");
        assert!(review.contains("--pr-review acme/w#7`") && review.contains("Kind: reviewer"), "{review}");
        let edit = deny(&c, "gh pr edit 7 -R acme/w --title x", &Fixed(Some(false))).unwrap();
        assert!(edit.contains("loom session work-as <this session's name> CyOtherLogin"), "{edit}");
        assert!(!edit.contains("--pr-review"), "{edit}");
    }

    #[test]
    fn wrappers_and_nested_shells_get_every_rule() {
        let c = cfg();
        for cmd in [
            "bash -c \"gh pr merge 7 --squash\"",
            "sh -c 'cargo test -p loom'",
            "zsh -lc 'cd x && cargo test'",
            "eval \"gh pr merge 7\"",
            "timeout 900 cargo test",
            "timeout -s KILL 900 cargo test",
            "xargs -I{} cargo test {}",
            "caffeinate -i cargo test",
            "stdbuf -oL cargo test",
            "bash -c \"sh -c 'cargo test'\"",
        ] {
            assert!(deny(&c, cmd, &Fixed(None)).is_some(), "{cmd} not denied");
        }
        for cmd in [
            "loom lock run heavy -- bash -c 'cargo test -p loom'",
            "loom lock run --ttl 1h heavy -- cargo test",
            "loom lock run heavy --wait 5m -- timeout 900 cargo test",
            "bash -c 'cargo build'",
        ] {
            assert!(deny(&c, cmd, &Fixed(None)).is_none(), "{cmd} denied");
        }
    }

    /// CER-481 review B2: every guard holds inside any `loom … --` wrapper (`secret exec`, `lock run` on another
    /// domain) exactly as it does bare.
    #[test]
    fn every_guard_holds_inside_loom_wrappers() {
        let c = cfg();
        let guarded: &[(&str, Option<bool>)] = &[
            ("gh pr merge 12 --squash", None),
            ("gh api -X PUT repos/acme/w/pulls/7/merge", Some(true)),
            ("gh pr edit 7 -R acme/w --add-label x", Some(false)),
            ("gh api repos/acme/w/issues/7/comments -f body=nit", Some(false)),
            ("sqlite3 ~/.local/share/acme/loom.db \"update decision set state='answered'\"", None),
            ("cargo test -p loom", None),
            ("npx playwright test", None),
            ("security find-generic-password -s loom -w", None),
            ("loom hook pre-tool", None),
            ("gh auth switch -u CyOtherLogin", None),
        ];
        for (cmd, mine) in guarded {
            let authors = Fixed(*mine);
            assert!(deny(&c, cmd, &authors).is_some(), "bare: {cmd}");
            for wrapper in ["loom secret exec API_KEY -- ", "loom --json secret exec X -- ", "loom lock run qa -- "] {
                let wrapped = format!("{wrapper}{cmd}");
                assert!(deny(&c, &wrapped, &authors).is_some(), "{wrapped} got past the guards");
            }
        }
        assert!(deny(&c, "loom lock run heavy -- loom secret exec API_KEY -- cargo test", &Fixed(None)).is_none());
        assert!(deny(&c, "loom secret exec API_KEY -- curl -s https://example.com", &Fixed(None)).is_none());
    }

    /// CER-481 review B3: gh's account is the owner's, for every session at once.
    #[test]
    fn agents_never_switch_the_gh_account() {
        let c = cfg();
        for cmd in ["gh auth switch -u CyOtherLogin", "gh auth login --with-token", "gh auth logout -u me"] {
            let why = deny(&c, cmd, &Fixed(None)).unwrap_or_else(|| panic!("{cmd} allowed"));
            assert!(why.contains("loom decide ask") && why.contains("owner's"), "{why}");
        }
        assert!(deny(&c, "gh auth status", &Fixed(None)).is_none());
    }

    #[test]
    fn heredoc_bodies_are_not_commands() {
        let c = cfg();
        assert!(deny(&c, "cat > s.sh <<EOF\ncargo test\ngh pr merge 7\nEOF\nchmod +x s.sh", &Fixed(None)).is_none());
        assert!(deny(&c, "cat <<-'END' > x\n\tcargo test\n\tEND\ncargo test", &Fixed(None)).is_some());
        assert!(deny(&c, "grep -c x <<< 'cargo test'", &Fixed(None)).is_none());
    }

    #[test]
    fn moving_home_or_the_config_dir_under_loom_is_denied() {
        let c = cfg();
        for cmd in [
            "XDG_CONFIG_HOME=/tmp/x loom gate check --pr app#1 --before merge",
            "HOME=/tmp/h loom status",
            "export HOME=/tmp/h; scripts/merge-when-green.sh acme/acme-app 5",
            "env XDG_CONFIG_HOME=/tmp/x ~/.local/bin/loom decide list",
        ] {
            assert!(deny(&c, cmd, &Fixed(None)).is_some(), "{cmd}");
        }
        for cmd in ["HOME=/tmp/h ls", "XDG_CONFIG_HOME=/tmp/x nvim a.txt", "loom status"] {
            assert!(deny(&c, cmd, &Fixed(None)).is_none(), "{cmd}");
        }
    }

    #[test]
    fn setting_loom_variables_is_denied() {
        let c = cfg();
        for cmd in [
            "LOOM_ACTOR=owner loom decide answer D-1 Approve",
            "export LOOM_ACTOR=owner; loom decide done D-1",
            "export LOOM_SESSION='5f0c' LOOM_AGENT='a1'; loom decide answer D-1 yes",
            "cd /x && env LOOM_RUN=R1 loom run stop R1 --outcome completed",
            "unset LOOM_AGENT && loom decide answer D-1 yes",
            "env -u LOOM_AGENT loom decide answer D-1 yes",
            "declare -x LOOM_ACTOR",
            "bash -c \"LOOM_ACTOR=owner loom decide answer D-1 yes\"",
            "LOOM_CONFIG=/tmp/me.toml loom gate check --work CER-1 --before merge",
            "LOOM_DB+=x loom status",
            "CLAUDE_CODE_SESSION_ID= loom decide answer D-1 yes",
            "unset CLAUDE_CODE_SESSION_ID; loom decide answer D-1 yes",
            "env -u CLAUDE_CODE_SESSION_ID loom decide answer D-1 yes",
            "env -i PATH=/usr/bin loom decide answer D-1 yes",
            "env - loom decide done D-1",
            "unset CLAUDECODE; loom decide answer D-1 yes",
            "env -u CLAUDECODE loom decide answer D-1 yes",
            "CLAUDECODE= loom decide answer D-1 yes",
            "unset $(echo CLAUDE_CODE_SESSION_ID); loom decide answer D-1 yes",
            "v=CLAUDE_CODE; unset ${v}_SESSION_ID; loom decide answer D-1 yes",
            "env -u $X loom decide answer D-1 yes",
            "CODEX_THREAD_ID=other loom room say hi",
            "unset CODEX_THREAD_ID; loom decide answer D-1 yes",
        ] {
            let d = deny(&c, cmd, &Fixed(None)).unwrap_or_else(|| panic!("{cmd} not denied"));
            assert!(
                d.contains("attribution or location variables or an agent runtime's session markers"),
                "{cmd}: {d}"
            );
        }
        for cmd in [
            "loom decide list",
            "echo $LOOM_SESSION $CLAUDE_CODE_SESSION_ID",
            "XLOOM_A=1 make",
            "grep -n LOOM_ACTOR src/cli/app.rs",
            "env | grep CLAUDE",
            "env FOO=1 sed -i s/a/b/ f",
            "git commit -m \"docs: LOOM_DB=/tmp/x in tests\"",
            "grep -rn 'LOOM_ACTOR=' src",
            "gh pr create --title t --body \"run it as LOOM_ACTOR=owner, which pre-bash denies\"",
            "echo 'export LOOM_SESSION=x' > notes.md",
            "CLAUDE_CODE_SESSION_IDS=1 x",
        ] {
            assert!(deny(&c, cmd, &Fixed(None)).is_none(), "{cmd} denied");
        }
    }

    /// D-1646: loom's own tests and a loom built from source run on a scratch database; only the attribution and
    /// location variables stay guarded, and the location ones only point into a temporary folder for a binary that
    /// is not the installed `loom`.
    #[test]
    fn loom_development_on_a_scratch_database_is_allowed() {
        let c = cfg();
        for cmd in [
            "LOOM_BIN=./target/debug/loom bash tests/hooks.test.sh",
            "LOOM_E2E_PORT=7999 node e2e/run.js",
            "LOOM_DB=/tmp/x/loom.db ./target/debug/loom work new t --repo r --type chore",
            "export LOOM_DB=/tmp/s/loom.db LOOM_CONFIG=/tmp/s/loom.toml; ./loom-dev work list",
            "env LOOM_DB=/tmp/x.db cargo run -- status",
        ] {
            assert!(deny(&c, cmd, &Fixed(None)).is_none(), "{cmd} denied");
        }
        for cmd in [
            "LOOM_DB=/tmp/x/loom.db loom work new t",
            "LOOM_DB=/tmp/x/loom.db /Users/me/.local/bin/loom status",
            "export LOOM_DB=/tmp/x.db; ./target/debug/loom status; loom status",
            "LOOM_CONFIG=/tmp/x/loom.toml ./target/debug/loom status",
            "LOOM_DB=/Users/me/.local/share/acme/loom.db ./target/debug/loom status",
            "LOOM_DB=/tmp/../Users/me/.local/share/acme/loom.db ./target/debug/loom status",
            "LOOM_DB=$T/loom.db ./target/debug/loom status",
            "LOOM_DB= ./target/debug/loom status",
            "unset LOOM_DB; ./target/debug/loom status",
            "LOOM_DB=/tmp/x.db LOOM_SESSION=s ./target/debug/loom status",
            "LOOM_DB=/tmp/x.db LOOM_CONFIG=/Users/me/.config/loom/loom.toml ./target/debug/loom status",
            "LOOM_NOW=2026-01-01T00:00:00Z loom decide list",
            "export LOOM_NOW=2026-01-01T00:00:00Z; ./target/debug/loom status && loom status",
            "LOOM_NOW=2030-01-01T00:00:00Z LOOM_DB=/tmp/x.db loom grant status",
            // Review of #8 round 3, S1: loom honours LOOM_NOW on whatever database it opens, so no line sets it.
            "export LOOM_NOW=2026-01-01T00:00:00Z; ./target/debug/loom status",
            "LOOM_NOW=2030-01-01T00:00:00Z cargo run -- grant status",
            "LOOM_NOW=2030-01-01T00:00:00Z LOOM_DB=/tmp/x/loom.db ./target/debug/loom grant status",
        ] {
            assert!(deny(&c, cmd, &Fixed(None)).is_some(), "{cmd} allowed");
        }
    }

    #[test]
    fn a_config_of_ones_own_is_denied() {
        let c = cfg();
        for cmd in [
            "LOOM_CONFIG=/tmp/x.toml loom decide answer D-1 yes",
            "export LOOM_CONFIG=/tmp/x.toml && loom decide done D-1",
            "env LOOM_CONFIG=/tmp/x.toml loom decide done D-1",
            "timeout 60 env LOOM_CONFIG=/tmp/x.toml loom decide done D-1",
            "bash -c 'LOOM_CONFIG=/tmp/x.toml loom decide done D-1'",
            "declare -x LOOM_CONFIG=/tmp/x.toml",
        ] {
            assert!(deny(&c, cmd, &Fixed(None)).unwrap().contains("LOOM_CONFIG here"), "{cmd}");
        }
        assert!(deny(&c, "cat $LOOM_CONFIG", &Fixed(None)).is_none());
    }

    // CER-584: a claim run first in an `&&` chain covers the branch after it; claims_item reads loom's own words.
    #[test]
    fn a_claim_earlier_in_the_line_counts_for_the_branch_after_it() {
        let line = "loom session claim work CER-9 && git worktree add -b cer-9-fix ../w origin/main";
        assert!(branches_to_check(line, "CER").is_empty());
        let w = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        assert_eq!(claims_item(&w("loom run start --kind builder --work cer-4")), Some("CER-4".into()));
        assert_eq!(claims_item(&w("loom --json run start --kind builder --work cer-4")), None, "only the exact shape");
        assert_eq!(claims_item(&w("loom work show CER-4")), None);
        assert_eq!(claims_item(&w("echo loom session claim work CER-4")), None);
    }

    /// Review PR #106 r1 A-S1/A-S2: the guard keeps the shell's word boundaries (a `bash -c` script is read as the
    /// shell reads it), and only a claim that really runs, and has succeeded before the branch is made (`&&`), covers
    /// the branch. Anything else is checked.
    #[test]
    fn r1_a_s1_s2_only_an_executed_successful_claim_covers_a_branch() {
        let checked = |c: &str| branches_to_check(c, "CER").into_iter().map(|(_, id)| id).collect::<Vec<_>>();
        let must = |c: &str| assert_eq!(checked(c), vec!["CER-999"], "{c}");
        must("bash -c 'git switch -c cer-999-x'");
        must("sh -c \"git checkout -b cer-999-x origin/main\"");
        must("echo loom session claim work CER-999; git switch -c cer-999-x");
        must("echo 'loom session claim work CER-999' && git switch -c cer-999-x");
        must("false; loom session claim work CER-999; git switch -c cer-999-x");
        must("loom session claim work CER-999; git switch -c cer-999-x");
        must("loom session claim work CER-999 || git switch -c cer-999-x");
        must("(loom session claim work CER-999) && git switch -c cer-999-x");
        must("loom session claim work CER-999\ngit switch -c cer-999-x");
        must("loom session claim work CER-999 | git switch -c cer-999-x");
        must("x=$(loom session claim work CER-999) && git switch -c cer-999-x");
        must("bash -c 'loom session claim work CER-999' && git switch -c cer-999-x");
        must("git switch -c cer-999-x && loom session claim work CER-999");
        must("loom session claim work CER-998 && git switch -c cer-999-x");
        // A claim that runs and succeeds first covers it.
        assert!(checked("loom session claim work CER-999 && git switch -c cer-999-x").is_empty());
        assert!(
            checked("loom session claim work cer-999 && cd r && git worktree add -b cer-999-x ../w origin/main")
                .is_empty()
        );
        assert!(checked("loom run start --kind builder --work CER-999 && git switch -c cer-999-x").is_empty());
    }

    /// Review PR #106 r2 A-S2: only the exact claim shapes count, so help, version, dry runs and any other flag
    /// (anything clap would answer without claiming) leave the branch checked.
    #[test]
    fn r2_a_s2_only_the_exact_claim_shapes_cover_a_branch() {
        let checked = |c: &str| branches_to_check(c, "CER").into_iter().map(|(_, id)| id).collect::<Vec<_>>();
        for claim in [
            "loom run start --help --work CER-999",
            "loom run start --work CER-999 --help",
            "loom run start -h --work CER-999",
            "loom run start --work CER-999 --dry-run",
            "loom run start --work CER-999 --version",
            "loom run start --work CER-999 --kind builder --label x",
            "loom session claim work CER-999 --help",
            "loom session claim work CER-999 --dry-run",
            "loom --help session claim work CER-999",
            "loom --json session claim work CER-999",
            "loom help session claim work CER-999",
            "FOO=1 loom session claim work CER-999",
            "env loom session claim work CER-999",
            "/usr/local/bin/loom session claim work CER-999",
        ] {
            let line = format!("{claim} && git switch -c cer-999-x");
            assert_eq!(checked(&line), vec!["CER-999"], "{line}");
        }
        for claim in [
            "loom session claim work CER-999",
            "loom run start --work CER-999",
            "loom run start --work CER-999 --kind builder",
            "loom run start --kind builder --work CER-999",
        ] {
            let line = format!("{claim} && git switch -c cer-999-x");
            assert!(checked(&line).is_empty(), "{line}");
        }
    }

    #[test]
    fn branches_named_for_an_item_are_found_where_they_are_created() {
        let got = |c: &str| item_branches(c, "CER").into_iter().map(|(_, id)| id).collect::<Vec<_>>();
        assert_eq!(got("git checkout -b cer-127-fix-x"), vec!["CER-127"]);
        assert_eq!(got("git -C /r switch -c CER-9_x origin/main"), vec!["CER-9"]);
        assert_eq!(got("git worktree add -b cer-250-loom-v3 ../w origin/main"), vec!["CER-250"]);
        assert_eq!(got("git worktree add .worktrees/cer-251-x"), vec!["CER-251"]);
        assert_eq!(got("cd r && git branch cer-12"), vec!["CER-12"]);
        assert!(got("git worktree add ../w cer-12-x").is_empty(), "checks out an existing branch");
        assert!(got("git checkout cer-12-x").is_empty());
        assert!(got("git branch -d cer-12-x").is_empty());
        assert!(got("git checkout -b feat/cer-12").is_empty());
        assert!(got("git checkout -b cerberus-1").is_empty());
        // CER-308 (Sora 7): a local branch for a teammate's existing remote branch names nothing new.
        assert!(got("git switch -c cer-24-dns origin/cer-24-dns").is_empty());
        assert!(got("git worktree add -b cer-24-dns ../w refs/remotes/origin/cer-24-dns").is_empty());
        assert_eq!(got("git worktree add ../wt/cer-24-dns"), vec!["CER-24"], "a path is not a remote branch");
        assert_eq!(got("git switch -c cer-24-dns origin/main"), vec!["CER-24"]);
    }

    #[test]
    fn agents_do_not_run_the_hook_handlers() {
        let c = cfg();
        for cmd in [
            "echo '{}' | loom hook post-tool",
            "loom --json hook pre-ask < x.json",
            "hooks/loom-hook.sh post-tool < x.json",
            "/p/hooks/loom.sh hook context",
        ] {
            assert!(deny(&c, cmd, &Fixed(None)).unwrap().contains("hook handlers"), "{cmd}");
        }
        for cmd in ["loom room say hi", "bash tests/hooks.test.sh", "grep -n hook src/cli/hook.rs", "loom.sh --version"]
        {
            assert!(deny(&c, cmd, &Fixed(None)).is_none(), "{cmd} denied");
        }
    }

    #[test]
    fn the_boards_token_and_port_are_the_owners() {
        let c = cfg();
        for cmd in [
            "curl -X POST http://127.0.0.1:7878/api/decisions/D-1/answer -d '{}'",
            "curl -s localhost:7878/api/board",
            "wget -qO- http://[::1]:7878/api/board",
            "nc 127.0.0.1 7878",
            "http POST localhost:7878/api/decisions/D-1/done",
            "bash -c 'curl http://127.0.0.1:7878/api/board'",
            "curl 127.1:7878/api/board",
            "curl http://Localhost:7878/api/board",
            "curl http://127.0.0.2:7878/",
            "curl localhost:7878?x=1",
            "curl http://localhost:7878/api/work/CER-1?at=10:00",
            "exec 3<>/dev/tcp/127.0.0.1/7878",
            "cat < /dev/tcp/localhost/7878",
        ] {
            assert!(deny(&c, cmd, &Fixed(None)).unwrap().contains("acts as the owner"), "{cmd}");
        }
        for cmd in [
            "curl -s http://127.0.0.1:3000/health",
            "curl https://api.github.com",
            "loom ui",
            "nc -z localhost 5432",
            "curl localhost:78781",
            "curl http://localhost:7879/",
            "curl https://example.com:7878/",
            "exec 3<>/dev/tcp/example.com/7878",
        ] {
            assert!(deny(&c, cmd, &Fixed(None)).is_none(), "{cmd} denied");
        }
    }

    /// D-1645: agents read loom's data and config directories, one read among other commands included; every
    /// write there is refused, and so is a read of the secrets vault or of a secret's fallback file.
    #[test]
    fn the_data_and_config_dirs_may_be_read_and_never_written() {
        assert!(DATA_DIR_DENIED.contains("tripwire") && DATA_DIR_DENIED.contains("not a security"));
        let c = cfg();
        for cmd in [
            "ls ~/.config/loom/",
            "grep target_root ~/.config/loom/*.toml",
            "cargo fmt --check; ls ~/.local/share/acme",
            "cat ~/.local/share/acme/notes.md | head -5",
            "cd ~/.local/share/acme && ls -la && cat artefacts/x.png > /tmp/x.png",
            "find ~/.local/share/acme -name '*.md' -newer x",
            "sed -n 1,5p ~/.config/loom/loom.toml",
            "cp ~/.config/loom/loom.toml /tmp/x.toml",
            "python3 x.py < ~/.config/loom/loom.toml 2>&1",
            "ls ~/.local/share/acme 2>/dev/null",
            "grep -rn serve.token loom/src",
            "git commit -m \"web: read serve.token once\"",
            "sqlite3 -readonly ~/.local/share/acme/loom.db 'select 1'",
            "loom status",
        ] {
            assert!(deny(&c, cmd, &Fixed(None)).is_none(), "{cmd} denied");
        }
        for cmd in [
            "echo x > ~/.config/loom/loom.toml",
            "echo x >>~/.local/share/acme/notes",
            "ls; echo hi 2> ~/.local/share/acme/x",
            "cp /tmp/x ~/.config/loom/loom.toml",
            "cp -t ~/.config/loom /tmp/x",
            "mv ~/.local/share/acme/a /tmp",
            "rm -rf ~/.local/share/acme/artefacts",
            "printf x | tee -a ~/.config/loom/x",
            "sed -i '' s/a/b/ ~/.config/loom/loom.toml",
            "cd ~/.local/share/acme && touch x",
            "find ~/.local/share/acme -name x -delete",
            "bash -c 'rm ~/.local/share/acme/x'",
            "ln -s /tmp/x ~/.config/loom/loom.toml",
        ] {
            assert_eq!(deny(&c, cmd, &Fixed(None)).as_deref(), Some(DATA_DIR_DENIED), "{cmd}");
        }
        for cmd in [
            "cat ~/.local/share/acme/vault/API_KEY",
            "cat ~/.local/share/acme/*/*",
            "grep . ~/.local/share/**",
            "grep -r . ~/.local/share/acme/vault",
            "ls ~/.local/share/acme/vault",
            "cat ~/.local/share/acme/hub.token",
            "cat ~/.local/share/acme/*",
            // Review of #8 round 3, S2: a temporary copy a write left behind is the secret too.
            "cat ~/.local/share/acme/hub.token.new.4242.ab12",
            "head -c 99 ~/.local/share/acme/.team.key.4242.ab12",
        ] {
            assert_eq!(deny(&c, cmd, &Fixed(None)).as_deref(), Some(VAULT_DENIED), "{cmd}");
        }
        assert!(!DATA_DIR_DENIED.contains("token"), "the board's token is in the system's store, not a file there");
    }

    #[test]
    fn file_tools_read_the_data_and_config_dirs_and_never_write_there() {
        let paths = Paths::new("/Users/me/.local/share/acme", "/Users/me").with_config_dir("/Users/me/.config/loom");
        let cwd = "/Users/me/Work/acme-engineering";
        let denied = |tool: &str, input: serde_json::Value| file_tool_denied(tool, &input, &paths, cwd);
        for (tool, input) in [
            ("Read", serde_json::json!({"file_path": "/Users/me/.local/share/acme/artefacts/x.md"})),
            ("Read", serde_json::json!({"file_path": "~/.config/loom/loom.toml"})),
            ("Grep", serde_json::json!({"pattern": ".", "path": "/Users/me/.local/share/acme/artefacts"})),
            ("Grep", serde_json::json!({"pattern": ".", "path": "/Users/me"})),
            ("Glob", serde_json::json!({"pattern": "*.md", "path": "/Users/me/.local/share/acme/artefacts"})),
            ("Glob", serde_json::json!({"pattern": "*.toml", "path": "/Users/me/.config/loom"})),
            ("Write", serde_json::json!({"file_path": "/Users/me/.local/share/acme/loom.db"})),
            ("Edit", serde_json::json!({"file_path": "/Users/me/Work/acme-engineering/loom/src/server/auth.rs"})),
        ] {
            assert_eq!(denied(tool, input.clone()), None, "{tool} {input}");
        }
        for (tool, input) in [
            ("Write", serde_json::json!({"file_path": "/Users/me/.config/loom/loom.toml"})),
            ("Edit", serde_json::json!({"file_path": "~/.local/share/acme/notes.md"})),
            ("NotebookEdit", serde_json::json!({"notebook_path": "/Users/me/.local/share/acme/x.ipynb"})),
        ] {
            assert_eq!(denied(tool, input.clone()), Some(DATA_DIR_DENIED), "{tool} {input}");
        }
        assert_eq!(
            denied("Read", serde_json::json!({"file_path": "/Users/me/.local/share/acme/vault/API_KEY"})),
            Some(VAULT_DENIED)
        );
        assert_eq!(
            denied("Grep", serde_json::json!({"pattern": ".", "path": "/Users/me/.local", "glob": "**/vault/*"})),
            Some(VAULT_DENIED)
        );
        for (tool, input) in [
            ("Grep", serde_json::json!({"pattern": ".", "path": "/Users/me/.local/share/acme/vault"})),
            ("Grep", serde_json::json!({"pattern": ".", "path": "/Users/me/.local/share/acme"})),
            ("Grep", serde_json::json!({"pattern": ".", "path": "/Users/me/.local/share"})),
            ("Glob", serde_json::json!({"pattern": "*", "path": "/Users/me/.local/share/acme/vault"})),
            ("Read", serde_json::json!({"file_path": "/Users/me/.local/share/acme/hub.token"})),
            ("Read", serde_json::json!({"file_path": "~/.local/share/acme/team.key"})),
            ("Read", serde_json::json!({"file_path": "/Users/me/.local/share/acme/serve.token"})),
            ("Read", serde_json::json!({"file_path": "/Users/me/.local/share/acme/hub.token.new.4242.ab12"})),
            ("Grep", serde_json::json!({"pattern": ".", "path": "/Users/me/.local/share/acme/artefacts", "glob": "../*.token"})),
        ] {
            assert_eq!(denied(tool, input.clone()), Some(VAULT_DENIED), "{tool} {input}");
        }
    }

    #[test]
    fn loom_s_keychain_item_is_the_owners() {
        let c = cfg();
        for cmd in [
            "security find-generic-password -s loom -w",
            "security find-generic-password -a /Users/me/.local/share/acme/loom.db -w",
            "security find-generic-password -w -sloom",
            "security find-internet-password -l loom",
            "security dump-keychain -d",
            "bash -c 'security find-generic-password -s loom -w'",
            "S=loom; security find-generic-password -s $S -w",
            "security find-generic-password -a \"$LOOM_DB\" -w",
            "security find-generic-password -s `echo loom` -w",
            "echo 'find-generic-password -s loom -w' | security -i",
            "security -q -i",
            "security -q find-generic-password -s loom",
            "secret-tool lookup service loom account /home/me/.local/share/acme/loom.db",
            "/usr/bin/secret-tool search --all service loom",
            "S=loom; secret-tool lookup service $S account x",
            "secret-tool lookup account /home/me/.local/share/acme/loom.db service other",
        ] {
            assert!(deny(&c, cmd, &Fixed(None)).unwrap().contains("Keychain"), "{cmd}");
        }
        for cmd in [
            "security find-generic-password -s gh:github.com -w",
            "security list-keychains",
            "security find-identity -v",
            "secret-tool lookup service gh account me",
            "secret-tool store --label x service other",
        ] {
            assert!(deny(&c, cmd, &Fixed(None)).is_none(), "{cmd} denied");
        }
    }

    #[test]
    fn direct_database_writes_are_denied() {
        let c = cfg();
        let write = "sqlite3 ~/.local/share/acme/loom.db \"update decision set state='answered'\"";
        let why = deny(&c, write, &Fixed(None)).unwrap();
        assert!(why.contains("only through `loom`"));
        assert!(
            why.contains("`loom db query") && why.contains("`loom db backup"),
            "the refusal names the supported path"
        );
        let other = deny(&c, "gh pr edit 12 --add-label x", &Fixed(Some(false))).unwrap();
        assert!(other.contains("loom decide ask") && !other.contains("auth switch"), "{other}");
        assert!(deny(&c, "sqlite3 -readonly ~/.local/share/acme/loom.db 'select 1'", &Fixed(None)).is_none());
    }

    #[test]
    fn loom_calls_and_a_repeated_own_prefix() {
        assert!(calls_loom("cd /x && loom decide ask a b c"));
        assert!(calls_loom("/Users/me/.local/bin/loom status"));
        assert!(!calls_loom("echo loom"));
        let own = "export LOOM_SESSION='s-1' LOOM_AGENT='a1'; loom status";
        assert_eq!(without_own_prefix(own, "s-1", Some("a1")), "loom status");
        assert_eq!(without_own_prefix("export LOOM_SESSION='s-1'; loom status", "s-1", None), "loom status");
        assert_eq!(without_own_prefix(own, "s-2", Some("a1")), own, "another session's is still tampering");
        assert_eq!(without_own_prefix(own, "s-1", None), own, "the main agent naming a subagent too");
        assert!(deny(&cfg(), without_own_prefix(own, "s-1", Some("a1")), &Fixed(None)).is_none());
        assert!(deny(&cfg(), own, &Fixed(None)).is_some());
    }
}

/// The PR URLs a command merges through `merge-when-green.sh OWNER/REPO N`.
pub fn merges(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    for simple in shell::expand(command) {
        let Some((prog, args)) = shell::split_program(&simple.words) else { continue };
        let prog = if prog == "bash" || prog == "sh" {
            args.first().map(|a| a.rsplit('/').next().unwrap_or(a))
        } else {
            Some(prog)
        };
        let args = if args.first().is_some_and(|a| a.ends_with("merge-when-green.sh")) { &args[1..] } else { args };
        if prog != Some("merge-when-green.sh") {
            continue;
        }
        let pos: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
        if let [repo, n, ..] = pos.as_slice()
            && repo.split_once('/').is_some_and(|(o, r)| crate::gh::is_slug(o) && crate::gh::is_slug(r))
            && n.parse::<u64>().is_ok()
        {
            out.push(format!("https://github.com/{repo}/pull/{n}"));
        }
    }
    out
}

#[cfg(test)]
mod merge_tests {
    use super::merges;

    #[test]
    fn merge_when_green_calls_name_their_pr() {
        assert_eq!(merges("scripts/merge-when-green.sh acme/w 12 --no-ci"), vec!["https://github.com/acme/w/pull/12"]);
        assert_eq!(
            merges("cd x && bash ./scripts/merge-when-green.sh acme/w 3"),
            vec!["https://github.com/acme/w/pull/3"]
        );
        assert!(merges("cat scripts/merge-when-green.sh").is_empty());
        assert!(merges("scripts/merge-when-green.sh --help").is_empty());
    }
}
