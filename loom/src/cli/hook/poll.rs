//! Polling: a Bash call whose purpose is to wait for something mechanical (design M1). It sleeps; it watches CI
//! until it ends; or it reads the state of a PR, a CI run or a commit's checks that the same agent already read in
//! the last ten minutes, with nothing pushed since, to see whether it changed. A first read is a look, not a wait,
//! and a read of a PR's words (title, body, files, comments) or a run's logs is neither. The pre-bash guard and
//! `loom replay` both read calls through `Looks`, so the rule and its measure cannot drift apart.

use std::collections::HashMap;
use std::time::Duration;

use super::shell;
use crate::clock::Ts;

/// A state read of the same target this soon after the last, with nothing pushed between, is a second look.
pub const REREAD_WITHIN: Duration = Duration::from_secs(10 * 60);

/// Words a shell puts before a command inside a loop or a branch (`until x; do sleep 5; done`).
const KEYWORDS: &[&str] = &["do", "then", "else", "elif", "while", "until", "if", "!", "time", "{"];

/// `gh pr view --json` fields that say where a PR stands rather than what it says.
const PR_STATE_FIELDS: &[&str] = &[
    "state",
    "statusCheckRollup",
    "mergeable",
    "mergeStateStatus",
    "reviewDecision",
    "headRefOid",
    "isDraft",
    "mergedAt",
    "closed",
    "number",
    "url",
];

/// `gh api` paths that read checks or CI runs.
const API_STATE_ENDS: &[&str] = &["/check-runs", "/check-suites", "/status", "/statuses"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Poll {
    /// `sleep`, whatever it waits for.
    Sleep,
    /// `gh pr checks --watch`, `gh run watch`: a look that blocks until CI ends.
    Watch,
    /// A PR's, a run's or a commit's state read again within `REREAD_WITHIN`, nothing pushed since.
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

/// One agent's recent state reads and its last push: what tells a second look from a first.
#[derive(Default)]
pub struct Looks {
    reads: HashMap<String, Ts>,
    pushed: Option<Ts>,
}

impl Looks {
    /// Whether the Bash call `command` at `at` polls; it is remembered for the calls after it.
    pub fn see(&mut self, command: &str, at: Ts) -> Option<Poll> {
        let simples = shell::expand(command);
        let programs: Vec<&[String]> = simples.iter().map(|s| without_keywords(&s.words)).collect();
        if programs.iter().any(|p| is_push(p)) {
            self.pushed = Some(at);
        }
        if programs.iter().any(|p| is_sleep(p)) {
            return Some(Poll::Sleep);
        }
        if programs.iter().any(|p| watches_ci(p)) {
            return Some(Poll::Watch);
        }
        let mut reread = false;
        for target in programs.iter().filter_map(|p| state_target(p)) {
            let last = self.reads.insert(target, at);
            reread |= last.is_some_and(|t| self.is_unchanged_since(t, at));
        }
        reread.then_some(Poll::Reread)
    }

    fn is_unchanged_since(&self, read: Ts, at: Ts) -> bool {
        let fresh = at.unix_ms() - read.unix_ms() < REREAD_WITHIN.as_millis() as i64;
        fresh && self.pushed.is_none_or(|p| p < read)
    }
}

/// The parts of a command `Looks` reads (sleeps, CI watches and state reads, pushes), each word quoted, and
/// nothing else: what `loom replay` keeps of a command. `Looks` reads it exactly as the whole command.
pub fn essence(command: &str) -> String {
    let kept: Vec<String> = shell::expand(command)
        .iter()
        .map(|s| without_keywords(&s.words))
        .filter(|p| is_sleep(p) || is_push(p) || watches_ci(p) || state_target(p).is_some())
        .map(|p| shell::program(p).iter().map(|w| shell::quote(w)).collect::<Vec<_>>().join(" "))
        .collect();
    kept.join("; ")
}

fn without_keywords(words: &[String]) -> &[String] {
    let skip = words.iter().take_while(|w| KEYWORDS.contains(&w.as_str())).count();
    &words[skip..]
}

fn is_sleep(cmd: &[String]) -> bool {
    shell::split_program(cmd).is_some_and(|(prog, _)| prog == "sleep")
}

fn is_push(cmd: &[String]) -> bool {
    shell::git_sub(cmd).is_some_and(|(sub, _)| sub == "push")
}

fn watches_ci(cmd: &[String]) -> bool {
    let pr = shell::gh_sub(cmd, "pr").is_some_and(|(sub, args)| sub == "checks" && args.iter().any(|a| a == "--watch"));
    pr || shell::gh_sub(cmd, "run").is_some_and(|(sub, _)| sub == "watch")
}

/// What a call reads the state of (`pr:<repo>#<n>`, `run:<id>`, `api:<path>`), or `None` when it reads none.
fn state_target(cmd: &[String]) -> Option<String> {
    if let Some((sub, args)) = shell::gh_sub(cmd, "pr") {
        let reads_state = match sub {
            "checks" => !args.iter().any(|a| a == "--watch"),
            "view" => {
                json_fields(&args).is_some_and(|f| !f.is_empty() && f.iter().all(|f| PR_STATE_FIELDS.contains(f)))
            }
            _ => false,
        };
        let pr = shell::pr_ref(&args);
        let repo = pr.as_ref().and_then(|p| p.repo.clone()).unwrap_or_else(|| ".".into());
        let number = pr.and_then(|p| p.number).map_or("head".into(), |n| n.to_string());
        return reads_state.then(|| format!("pr:{repo}#{number}"));
    }
    if let Some((sub, args)) = shell::gh_sub(cmd, "run") {
        if sub != "view" || args.iter().any(|a| a.starts_with("--log")) {
            return None;
        }
        let id = args.iter().find(|a| !a.starts_with('-') && a.chars().all(|c| c.is_ascii_digit()))?;
        return Some(format!("run:{id}"));
    }
    let api = shell::gh_api(cmd).filter(|a| !a.writes)?;
    let path = api.path.split('?').next().unwrap_or_default();
    API_STATE_ENDS.iter().any(|end| path.ends_with(end)).then(|| format!("api:{path}"))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn at(min: i64) -> Ts {
        Ts::from_unix_ms(1_800_000_000_000 + min * 60_000)
    }

    #[test]
    fn sleeps_poll_wherever_the_shell_runs_them() {
        let mut l = Looks::default();
        assert_eq!(l.see("until gh pr checks 12 | grep -q pass; do sleep 10; done", at(0)), Some(Poll::Sleep));
        assert_eq!(l.see("sleep 240; cat /tmp/out | tail -3", at(1)), Some(Poll::Sleep));
        assert_eq!(l.see("bash -c 'sleep 5 && curl localhost:8080'", at(2)), Some(Poll::Sleep));
    }

    #[test]
    fn watching_ci_polls() {
        let mut l = Looks::default();
        assert_eq!(l.see("gh pr checks 12 --watch", at(0)), Some(Poll::Watch));
        assert_eq!(l.see("gh -R o/r run watch 99", at(0)), Some(Poll::Watch));
    }

    #[test]
    fn a_state_read_polls_only_as_a_second_look_with_nothing_pushed() {
        let mut l = Looks::default();
        assert_eq!(l.see("gh pr checks 12 --repo o/r", at(0)), None, "a first look");
        assert_eq!(l.see("gh pr view 12 -R o/r --json statusCheckRollup,state", at(2)), Some(Poll::Reread));
        assert_eq!(l.see("gh pr checks 13 --repo o/r", at(3)), None, "another PR is a first look");
        assert_eq!(l.see("git push origin HEAD", at(4)), None);
        assert_eq!(l.see("gh pr checks 12 --repo o/r", at(5)), None, "a push changes what CI says");
        assert_eq!(l.see("gh pr checks 12 --repo o/r", at(16)), None, "ten minutes on, a look is new");
        assert_eq!(l.see("gh run view 991", at(20)), None);
        assert_eq!(l.see("gh run view 991 --json status,conclusion", at(21)), Some(Poll::Reread));
        let api = "gh api repos/o/r/commits/abc/check-runs";
        assert_eq!((l.see(api, at(22)), l.see(api, at(23))), (None, Some(Poll::Reread)));
    }

    #[test]
    fn reading_what_a_pr_says_or_a_runs_logs_never_polls() {
        let mut l = Looks::default();
        for min in 0..3 {
            assert_eq!(l.see("gh pr view 12 --json title,body", at(min)), None);
            assert_eq!(l.see("gh pr view 12", at(min)), None);
            assert_eq!(l.see("gh run view 991 --log-failed", at(min)), None);
        }
        for cmd in ["gh pr create --title t", "echo 'sleep 10'", "grep -r sleep src", "gh run list"] {
            assert_eq!(l.see(cmd, at(5)), None, "{cmd}");
        }
    }

    #[test]
    fn the_essence_of_a_command_reads_the_same_as_the_command() {
        let lines = [
            "cd /w && until gh pr checks 12 --repo o/r | grep -q pass; do sleep 10; done",
            "gh pr view 12 --json statusCheckRollup --jq '.statusCheckRollup[] | .name'",
            "git push origin cer-1 && gh pr checks 12",
            "SECRET=x npm test",
        ];
        let (mut whole, mut kept) = (Looks::default(), Looks::default());
        for (i, line) in lines.iter().cycle().take(8).enumerate() {
            assert_eq!(whole.see(line, at(i as i64)), kept.see(&essence(line), at(i as i64)), "{line}");
        }
        assert_eq!(essence("SECRET=x npm test"), "");
    }
}
