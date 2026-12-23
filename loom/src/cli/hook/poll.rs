//! Polling: a Bash call whose purpose is to wait for something mechanical (design M1). It sleeps; it watches CI
//! until it ends; or it reads only state the same agent already read, with no head of that repo pushed, no `gh`
//! write of its own to that repo (a merge, a review, a rerun...) and no CI or head wait of its fired since, to see
//! whether it changed. No gap makes such a read new: until then, the state can only have moved in a way a wait would
//! have told the agent. A timer, a timeout or any other wait's end tells nothing about the repository, so a read
//! after one is still a poll. State is read per facet (a PR's checks, head, state, mergeability, review; a run; a
//! run list; a commit's checks) of one repository, named by `-R` or by the directory the call runs in, so a head
//! lookup and a first CI read are two looks. A first read is a look, not a
//! wait, and a read of a PR's words (title, body, files, comments) or a run's logs is neither. The pre-bash guard and
//! `loom replay` both read calls through `Looks`, so the rule and its measure cannot drift apart.

use std::collections::{BTreeSet, HashSet};

use serde_json::Value;
use sha2::Digest;

use super::shell;
use crate::domain::event::ty;
use crate::domain::model::Event;
use crate::store::EventQuery;

/// `gh` subcommands that change state a read sees: a PR's state, head, base or review, or the runs of a repository.
const STATE_WRITES: &[(&str, &[&str])] = &[
    ("pr", &["merge", "ready", "close", "reopen", "edit", "review", "create"]),
    ("run", &["rerun", "cancel"]),
    ("workflow", &["run"]),
];

/// Words a shell puts before a command inside a loop or a branch (`until x; do sleep 5; done`).
const KEYWORDS: &[&str] = &["do", "then", "else", "elif", "while", "until", "if", "!", "time", "{"];

/// `gh pr view --json` fields that say where a PR stands, and the facet of its state each reads. `number` and
/// `url` name the PR and read no state.
const PR_STATE_FIELDS: &[(&str, Option<&str>)] = &[
    ("statusCheckRollup", Some("checks")),
    ("headRefOid", Some("head")),
    ("state", Some("state")),
    ("closed", Some("state")),
    ("mergedAt", Some("state")),
    ("isDraft", Some("state")),
    ("mergeable", Some("mergeable")),
    ("mergeStateStatus", Some("mergeable")),
    ("reviewDecision", Some("review")),
    ("number", None),
    ("url", None),
];

/// `gh run list --json` fields that read where runs stand.
const RUN_STATE_FIELDS: &[&str] = &["status", "conclusion", "updatedAt", "startedAt"];

/// `gh run list` flags that shape its output, not which runs it reads.
const RUN_OUTPUT_FLAGS: &[&str] = &["--json", "--jq", "-q", "--template", "-t"];

/// `gh api` paths that read checks or CI runs.
const API_STATE_ENDS: &[&str] = &["/check-runs", "/check-suites", "/status", "/statuses"];

/// The repository a read of a PR or run names with `-R dir:<key>` when the call names none: the directory it ran
/// in, by key. `essence` writes it in, so a kept command names its repository as the whole one did.
const DIR_REPO: &str = "dir:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Poll {
    /// `sleep`, whatever it waits for.
    Sleep,
    /// `gh pr checks --watch`, `gh run watch`: a look that blocks until CI ends.
    Watch,
    /// Only state read before, nothing pushed and no wait ended since.
    Reread,
}

impl Poll {
    pub fn as_str(self) -> &'static str {
        match self {
            Poll::Sleep => "sleep",
            Poll::Watch => "watch",
            Poll::Reread => "reread",
        }
    }
}

/// One facet of state in one repository: `repo` as `-R` names it (lowercased) or `dir:<key>`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Target {
    repo: String,
    what: String,
}

/// The state one agent has read since it last moved (a push, a `gh` write) or a CI or head wait of its fired: what
/// tells a second look from a first.
#[derive(Default)]
pub struct Looks {
    reads: HashSet<Target>,
}

impl Looks {
    /// Whether the Bash call `command`, run in `cwd`, polls; its reads are remembered for the calls after it.
    pub fn see(&mut self, command: &str, cwd: Option<&str>) -> Option<Poll> {
        let programs = programs(command, cwd);
        if programs.iter().any(|(p, _)| is_sleep(p)) {
            return Some(Poll::Sleep);
        }
        if programs.iter().any(|(p, _)| watches_ci(p)) {
            return Some(Poll::Watch);
        }
        for (_, repo) in programs.iter().filter(|(p, _)| state_write(p).is_some()) {
            self.moved((!repo.starts_with(DIR_REPO)).then_some(repo.as_str()));
        }
        let targets: BTreeSet<Target> = programs.iter().flat_map(|(p, repo)| state_targets(p, repo)).collect();
        let again = !targets.is_empty() && targets.iter().all(|t| self.reads.contains(t));
        self.reads.extend(targets);
        again.then_some(Poll::Reread)
    }

    /// State of `repo` moved (`None`: a repository loom could not name, such as a write known only by its
    /// directory, whose remote neither the log nor a replay of it can read): a push that changed a head, or the
    /// agent's own `gh` write. Its state reads, and those of calls that named no repository, start over; with `None`,
    /// every read does.
    pub fn moved(&mut self, repo: Option<&str>) {
        let repo = repo.map(str::to_lowercase);
        self.reads.retain(|t| match &repo {
            Some(r) => *r != t.repo && !t.repo.starts_with(DIR_REPO),
            None => false,
        });
    }

    /// A CI or head wait the agent armed fired: the PR's state changed, so reading it again is a first look.
    pub fn waited(&mut self) {
        self.reads.clear();
    }

    /// What one recorded event tells the rule: a Bash call of the caller, read in the directory it ran in; a push by
    /// anyone that moved a ref (one recorded before pushes said whether they did counts as moving one); the fire of
    /// one of the caller's CI or head waits. Which events are the caller's is for whoever feeds them: the pre-bash
    /// guard reads its run's calls and waits and everyone's pushes through this, and `loom replay` the whole log.
    pub fn see_event(&mut self, e: &Event) -> Option<Poll> {
        let text = |k: &str| e.data.get(k).and_then(Value::as_str);
        match e.kind.as_str() {
            ty::TOOL_BASH => return self.see(e.subject.as_deref().unwrap_or_default(), text("cwd")),
            ty::GIT_PUSH if e.data.get("changed").and_then(Value::as_bool).unwrap_or(true) => self.moved(text("repo")),
            ty::WAIT_FIRE if is_state_wait(e) => self.waited(),
            _ => {}
        }
        None
    }
}

/// The waits on a PR's state: the only ones whose end moves state a read sees.
pub const STATE_WAITS: [&str; 2] = ["ci", "head"];

/// Whether `e` is the end of a wait on a PR's state (`STATE_WAITS`).
pub fn is_state_wait(e: &Event) -> bool {
    e.data.get("on").and_then(Value::as_str).is_some_and(|on| STATE_WAITS.contains(&on))
}

/// The newest fire of a state wait of `run` in `session`: read on the session's (session, type, seq) index, so it
/// walks only the session's wait fires, newest first, and stops at the first.
pub fn last_state_wait(session: &str, run: &str) -> EventQuery {
    EventQuery {
        kinds: vec![ty::WAIT_FIRE.into()],
        session_id: Some(session.into()),
        run_id: Some(run.into()),
        on: STATE_WAITS.map(String::from).to_vec(),
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    }
}

/// Each program the shell runs for `command`, without its loop keywords, and the repository a `gh` call in it
/// names: its `-R` or its api path's `repos/<owner>/<name>`, else the directory it runs in (`cwd` walked through
/// the `cd`s before it).
fn programs(command: &str, cwd: Option<&str>) -> Vec<(Vec<String>, String)> {
    let simples = shell::expand(command);
    let dirs: Vec<Option<String>> = match cwd {
        Some(cwd) => super::coord::walk(&simples, cwd).into_iter().map(|(_, d)| Some(d)).collect(),
        None => simples.iter().filter(|s| !is_cd(&s.words)).map(|_| None).collect(),
    };
    let words = simples.iter().filter(|s| !is_cd(&s.words)).map(|s| without_keywords(&s.words).to_vec());
    words
        .zip(dirs)
        .map(|(p, dir)| {
            let named = named_repo(&p).or_else(|| api_repo(&p));
            let repo = named.unwrap_or_else(|| format!("{DIR_REPO}{}", dir_key(dir.as_deref())));
            (p, repo)
        })
        .collect()
}

/// A `cd` the walk follows (`coord::walk`): one with a directory.
fn is_cd(words: &[String]) -> bool {
    matches!(shell::split_program(words), Some(("cd", [_, ..])))
}

/// The `-R`/`--repo` a `gh` call names, lowercased; a `dir:` one as written.
fn named_repo(cmd: &[String]) -> Option<String> {
    let (_, args) = shell::split_program(cmd).filter(|(prog, _)| *prog == "gh")?;
    let at = args.iter().position(|a| a == "-R" || a == "--repo" || a.starts_with("--repo="))?;
    let value = match args[at].strip_prefix("--repo=") {
        Some(v) => v.to_string(),
        None => args.get(at + 1)?.clone(),
    };
    let bare = value.trim_start_matches("https://").trim_start_matches("github.com/").trim_end_matches('/');
    Some(if bare.starts_with(DIR_REPO) { bare.to_string() } else { bare.to_lowercase() })
}

/// The repository a `gh api` path names literally (`repos/o/r/...`; not `{owner}/{repo}`, which `gh` fills from
/// the directory), lowercased.
fn api_repo(cmd: &[String]) -> Option<String> {
    let api = shell::gh_api(cmd)?;
    let mut parts = api.path.trim_start_matches('/').splitn(4, '/');
    let (owner, name) = match (parts.next(), parts.next(), parts.next()) {
        (Some("repos"), Some(owner), Some(name)) => (owner, name.split('?').next().unwrap_or_default()),
        _ => return None,
    };
    let literal = |s: &str| !s.is_empty() && !s.contains(['{', ':']);
    (literal(owner) && literal(name)).then(|| format!("{owner}/{name}").to_lowercase())
}

/// A key for a directory that names it without spelling it.
fn dir_key(dir: Option<&str>) -> String {
    let digest = sha2::Sha256::digest(dir.unwrap_or_default().as_bytes());
    digest.iter().take(6).map(|b| format!("{b:02x}")).collect()
}

/// The parts of a command `Looks` reads (sleeps, CI watches and state reads), each word quoted and, when the call's
/// directory is known, each read naming its repository with `-R`, and nothing else: what `loom replay` keeps of a
/// command. `Looks` reads it, with no directory, exactly as it reads the whole command in `cwd`.
pub fn essence(command: &str, cwd: Option<&str>) -> String {
    let kept: Vec<String> = programs(command, cwd)
        .into_iter()
        .filter(|(p, repo)| {
            is_sleep(p) || watches_ci(p) || !state_targets(p, repo).is_empty() || state_write(p).is_some()
        })
        .map(|(p, repo)| {
            let named = named_repo(&p).is_some();
            let (mut words, has_repo) = match state_write(&p) {
                Some(write) => (write, false),
                None => (shell::program(&p).to_vec(), named),
            };
            if (cwd.is_some() || named) && !has_repo && words.first().is_some_and(|w| w == "gh") {
                words.splice(1..1, ["-R".to_string(), repo]);
            }
            words.iter().map(|w| shell::quote(w)).collect::<Vec<_>>().join(" ")
        })
        .collect();
    kept.join("; ")
}

/// A `gh` call that changes state a read sees, as the essence keeps it: its command and subcommand (`gh pr merge`),
/// or an api write as a POST to its path, never its arguments or body.
fn state_write(cmd: &[String]) -> Option<Vec<String>> {
    for (group, subs) in STATE_WRITES {
        if let Some((sub, _)) = shell::gh_sub(cmd, group).filter(|(sub, _)| subs.contains(sub)) {
            return Some(["gh", *group, sub].map(str::to_string).to_vec());
        }
    }
    let api = shell::gh_api(cmd).filter(|a| a.writes)?;
    let path = api.path.split('?').next().unwrap_or_default().to_string();
    Some(vec!["gh".into(), "api".into(), "-X".into(), "POST".into(), path])
}

fn without_keywords(words: &[String]) -> &[String] {
    let skip = words.iter().take_while(|w| KEYWORDS.contains(&w.as_str())).count();
    &words[skip..]
}

fn is_sleep(cmd: &[String]) -> bool {
    shell::split_program(cmd).is_some_and(|(prog, _)| prog == "sleep")
}

fn watches_ci(cmd: &[String]) -> bool {
    let pr = shell::gh_sub(cmd, "pr").is_some_and(|(sub, args)| sub == "checks" && watch_flag(&args));
    pr || shell::gh_sub(cmd, "run").is_some_and(|(sub, _)| sub == "watch")
}

/// `--watch`, or `--watch=<v>` with any value but false.
fn watch_flag(args: &[String]) -> bool {
    args.iter().any(|a| match a.strip_prefix("--watch") {
        Some("") => true,
        Some(v) => v.strip_prefix('=').is_some_and(|v| !matches!(v.to_ascii_lowercase().as_str(), "false" | "0")),
        None => false,
    })
}

/// The state facets a call reads in `repo`; empty when it reads none.
fn state_targets(cmd: &[String], repo: &str) -> Vec<Target> {
    let target = |what: String| Target { repo: repo.to_string(), what };
    if let Some((sub, args)) = shell::gh_sub(cmd, "pr") {
        let number = shell::pr_ref(&args).and_then(|p| p.number).map_or("head".into(), |n| n.to_string());
        let facets: Vec<&str> = match sub {
            "checks" if !watch_flag(&args) => vec!["checks"],
            "view" => json_fields(&args).map(|f| pr_facets(&f)).unwrap_or_default(),
            _ => vec![],
        };
        return facets.into_iter().map(|f| target(format!("pr#{number}:{f}"))).collect();
    }
    if let Some((sub, args)) = shell::gh_sub(cmd, "run") {
        return match sub {
            "view" if !args.iter().any(|a| a.starts_with("--log")) => {
                let id = args.iter().find(|a| !a.starts_with('-') && a.chars().all(|c| c.is_ascii_digit()));
                id.map(|id| target(format!("run:{id}"))).into_iter().collect()
            }
            "list" if json_fields(&args).is_none_or(|f| f.iter().any(|f| RUN_STATE_FIELDS.contains(f))) => {
                vec![target(format!("runs:{}", run_filters(&args)))]
            }
            _ => vec![],
        };
    }
    let Some(api) = shell::gh_api(cmd).filter(|a| !a.writes) else { return vec![] };
    let path = api.path.split('?').next().unwrap_or_default();
    match API_STATE_ENDS.iter().any(|end| path.ends_with(end)) {
        true => vec![target(format!("api:{path}"))],
        false => vec![],
    }
}

/// The facets `fields` read, when every field is a state field and at least one reads state; else none.
fn pr_facets(fields: &[&str]) -> Vec<&'static str> {
    let facet = |f: &str| PR_STATE_FIELDS.iter().find(|(name, _)| *name == f).map(|(_, facet)| *facet);
    let Some(facets) = fields.iter().map(|f| facet(f)).collect::<Option<Vec<_>>>() else { return vec![] };
    let mut out: Vec<&str> = facets.into_iter().flatten().collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// What a `gh run list` reads: its filters (branch, workflow, commit, status, limit...) as `flag=value` pairs,
/// sorted, without its output shaping or its repository. A pair is one filter: `--branch a --workflow b` and
/// `--branch b --workflow a` read different runs.
fn run_filters(args: &[String]) -> String {
    let mut filters = Vec::new();
    let mut words = args.iter().peekable();
    while let Some(word) = words.next() {
        let takes_value = word.starts_with('-') && !word.contains('=');
        let filter = match words.next_if(|value| takes_value && !value.starts_with('-')) {
            Some(value) => format!("{word}={value}"),
            None => word.clone(),
        };
        let flag = filter.split('=').next().unwrap_or_default();
        if !RUN_OUTPUT_FLAGS.contains(&flag) && !matches!(flag, "-R" | "--repo") {
            filters.push(filter);
        }
    }
    filters.sort();
    filters.join(" ")
}

/// The fields of `--json a,b` or `--json=a,b`; `None` when the call has no `--json`.
fn json_fields(args: &[String]) -> Option<Vec<&str>> {
    let at = args.iter().position(|a| a == "--json" || a.starts_with("--json="))?;
    let list = match args[at].strip_prefix("--json=") {
        Some(v) => v,
        None => args.get(at + 1).map(String::as_str).unwrap_or_default(),
    };
    Some(list.split(',').map(str::trim).filter(|f| !f.is_empty()).collect())
}

/// Why the guard refuses a polling call, and the wait that replaces it.
pub fn refusal(poll: Poll) -> String {
    let what = match poll {
        Poll::Sleep => "`sleep` spends a model call waiting",
        Poll::Watch => "watching CI spends a model call for as long as it runs",
        Poll::Reread => {
            "you read this before, and nothing has moved it since (no push, no `gh` write of yours, no CI or head \
             wait of yours ended); looking again spends a model call"
        }
    };
    format!(
        "{what}. Arm a wait instead and run it in the background; you are told once when it ends. CI on a PR: \
         `loom wait ci <repo>#<n>`; a new head: `loom wait head <repo>#<n>`; an answer: `loom wait ask D-n`; a reply: \
         `loom wait reply M-n`; a process: `loom wait pid <pid>`; a server: `loom wait port <port>`; time: `loom wait \
         timer 10m`. A command of your own: run it in the background instead. A session can arm with `--detach` and \
         end its turn; loom wakes it."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn see(l: &mut Looks, command: &str) -> Option<Poll> {
        l.see(command, Some("/w/app"))
    }

    #[test]
    fn sleeps_poll_wherever_the_shell_runs_them() {
        let mut l = Looks::default();
        assert_eq!(see(&mut l, "until gh pr checks 12 | grep -q pass; do sleep 10; done"), Some(Poll::Sleep));
        assert_eq!(see(&mut l, "sleep 240; cat /tmp/out | tail -3"), Some(Poll::Sleep));
        assert_eq!(see(&mut l, "bash -c 'sleep 5 && curl localhost:8080'"), Some(Poll::Sleep));
    }

    /// Review S22: a watch flag is read by its value.
    #[test]
    fn watching_ci_polls_whatever_the_flag_spelling() {
        let mut l = Looks::default();
        for watch in ["gh pr checks 12 --watch", "gh pr checks 12 --watch=true", "gh -R o/r run watch 99"] {
            assert_eq!(see(&mut l, watch), Some(Poll::Watch), "{watch}");
        }
        assert_eq!(see(&mut l, "gh pr checks 12 --watch=false"), None, "a first look at the checks");
    }

    #[test]
    fn a_state_read_polls_only_as_a_second_look_at_every_facet_it_reads() {
        let mut l = Looks::default();
        assert_eq!(see(&mut l, "gh pr checks 12 --repo o/r"), None, "a first look");
        assert_eq!(see(&mut l, "gh pr view 12 -R O/R --json statusCheckRollup"), Some(Poll::Reread));
        assert_eq!(see(&mut l, "gh pr view 12 -R o/r --json statusCheckRollup,state"), None, "its state is new");
        assert_eq!(see(&mut l, "gh pr checks 13 --repo o/r"), None, "another PR is a first look");
        assert_eq!(see(&mut l, "gh pr checks 12 --repo o/r"), Some(Poll::Reread), "no gap makes a look new");
        assert_eq!(see(&mut l, "gh run view 991"), None);
        assert_eq!(see(&mut l, "gh run view 991 --json status,conclusion"), Some(Poll::Reread));
        let api = "gh api repos/o/r/commits/abc/check-runs";
        assert_eq!((see(&mut l, api), see(&mut l, api)), (None, Some(Poll::Reread)));
    }

    /// Review S21: a head lookup and the first CI read are two looks, and one PR number in two directories is two
    /// PRs.
    #[test]
    fn a_head_lookup_then_the_first_ci_read_are_two_looks() {
        let mut l = Looks::default();
        assert_eq!(see(&mut l, "gh pr view 12 -R o/r --json headRefOid"), None);
        assert_eq!(see(&mut l, "gh pr checks 12 -R o/r"), None, "the checks were never read");
        assert_eq!(l.see("gh pr checks 12", Some("/w/one")), None);
        assert_eq!(l.see("gh pr checks 12", Some("/w/two")), None, "another directory's #12");
        assert_eq!(l.see("cd /w/one && gh pr checks 12", Some("/w")), Some(Poll::Reread));
    }

    /// Review S22: the same run list read again polls; only a push that changed a head of its repo (as recorded,
    /// never the command alone) or the end of a wait starts the reads over.
    #[test]
    fn run_lists_poll_and_only_a_recorded_push_or_a_wait_starts_over() {
        let mut l = Looks::default();
        let list = "gh run list -R o/r --branch item-1 --json status,conclusion";
        assert_eq!(see(&mut l, list), None);
        assert_eq!(see(&mut l, "gh run list -R o/r --json status --branch item-1 -q ."), Some(Poll::Reread));
        assert_eq!(see(&mut l, "gh run list -R o/r --json databaseId,headBranch"), None, "no state field");
        assert_eq!(see(&mut l, "git push --dry-run origin item-1"), None);
        assert_eq!(see(&mut l, list), Some(Poll::Reread), "a dry run pushed nothing");
        l.moved(Some("other/repo"));
        assert_eq!(see(&mut l, list), Some(Poll::Reread), "a push elsewhere changes nothing here");
        l.moved(Some("O/R"));
        assert_eq!(see(&mut l, list), None, "a push to its repo starts over");
        l.waited();
        assert_eq!(see(&mut l, list), None, "a wait that ended starts over");
    }

    /// Review S41: a run list's filter keeps its own value.
    #[test]
    fn run_lists_with_their_filter_values_swapped_read_different_runs() {
        let mut l = Looks::default();
        assert_eq!(see(&mut l, "gh run list -R o/r --branch a --workflow b --json status"), None);
        assert_eq!(see(&mut l, "gh run list -R o/r --branch b --workflow a --json status"), None);
        assert_eq!(see(&mut l, "gh run list -R o/r --workflow=b --json status --branch a"), Some(Poll::Reread));
    }

    #[test]
    fn reading_what_a_pr_says_or_a_runs_logs_never_polls() {
        let mut l = Looks::default();
        for _ in 0..3 {
            assert_eq!(see(&mut l, "gh pr view 12 --json title,body"), None);
            assert_eq!(see(&mut l, "gh pr view 12 --json number,url"), None);
            assert_eq!(see(&mut l, "gh pr view 12"), None);
            assert_eq!(see(&mut l, "gh run view 991 --log-failed"), None);
        }
        for cmd in ["gh pr create --title t", "echo 'sleep 10'", "grep -r sleep src"] {
            assert_eq!(see(&mut l, cmd), None, "{cmd}");
        }
    }

    #[test]
    fn the_essence_of_a_command_reads_the_same_as_the_command() {
        let lines = [
            "cd /w && until gh pr checks 12 --repo o/r | grep -q pass; do sleep 10; done",
            "gh pr view 12 --json statusCheckRollup --jq '.statusCheckRollup[] | .name'",
            "cd /w/two && gh pr checks 12",
            "gh run list --branch b",
            "gh api repos/o/r/commits/abc/check-runs",
            "gh pr merge 12 -R o/r --squash --body 'ship it'",
            "gh api -X PUT repos/o/r/pulls/12/merge -f merge_method=squash",
            "SECRET=x npm test",
        ];
        let (mut whole, mut kept) = (Looks::default(), Looks::default());
        for line in lines.iter().cycle().take(16) {
            let essence = essence(line, Some("/w/one"));
            assert_eq!(whole.see(line, Some("/w/one")), kept.see(&essence, None), "{line}");
            assert!(!essence.contains("/w/"), "a directory is kept only as a key: {essence}");
        }
        assert_eq!(essence("SECRET=x npm test", Some("/w")), "");
        let merge = lines.iter().find(|l| l.starts_with("gh pr merge")).unwrap();
        assert_eq!(essence(merge, Some("/w")), "'gh' '-R' 'o/r' 'pr' 'merge'", "a write keeps no argument or body");
        let api = lines.iter().find(|l| l.contains("-X PUT")).unwrap();
        assert_eq!(essence(api, Some("/w")), "'gh' '-R' 'o/r' 'api' '-X' 'POST' 'repos/o/r/pulls/12/merge'");
        for line in lines {
            let once = essence(line, Some("/w/one"));
            assert_eq!(essence(&once, None), once, "a kept command keeps itself: {line}");
        }
    }
}
