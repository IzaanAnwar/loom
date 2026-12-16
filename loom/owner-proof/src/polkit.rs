//! Linux: polkit asks for the user's own password (`auth_self`) for loom's action, the way `systemctl` asks for an
//! admin's. `pkcheck` checks this very process; when no desktop agent is there to show the prompt, a terminal agent
//! (`pkttyagent`) is started for this process first, so the prompt appears in the owner's terminal.
//!
//! The action is not built into polkit: the owner installs `owner-proof/org.loom.owner-proof.policy` once (README,
//! "Owner proof"). Until then, and on a system without polkit, owner acts from the terminal refuse with the board.

use crate::refused;

/// loom's polkit action; the policy file next to this crate declares it.
pub const ACTION: &str = "org.loom.owner-proof";

/// The fixed programs, never looked up on PATH.
pub const PKCHECK: &str = "/usr/bin/pkcheck";
pub const PKTTYAGENT: &str = "/usr/bin/pkttyagent";

/// What `pkcheck` exiting means (`man pkcheck`): `None` is no exit code at all, the prompt left unanswered until loom
/// stopped it. `stderr` tells an action nobody installed apart from other errors.
pub fn verdict(code: Option<i32>, stderr: &str) -> Result<(), String> {
    let why = match code {
        Some(0) => return Ok(()),
        Some(1) => "your system password prompt said no",
        Some(2) => "no password prompt can be shown here: polkit found no agent to ask you",
        Some(3) => "the password prompt was closed",
        None => "the password prompt timed out",
        Some(_) if stderr.contains("not registered") || stderr.contains("does not exist") => {
            "loom's polkit action is not installed: see Owner proof in the README"
        }
        Some(_) => "polkit could not check you",
    };
    Err(refused(why))
}

/// What `pkcheck` says before any prompt (without `--allow-user-interaction`, CER-658): only "it needs you" (2) lets
/// loom ask. A yes without asking (0: a polkit rule or a kept answer allows it) proves nobody is at the keyboard, so
/// it refuses; anything else refuses as the prompt would.
pub fn silent_verdict(code: Option<i32>, stderr: &str) -> Result<(), String> {
    match code {
        Some(2) => Ok(()),
        Some(0) => Err(refused(
            "polkit allows loom's owner check without asking you (a rule or a kept answer), so it proves nobody is at \
             the keyboard",
        )),
        _ => verdict(code, stderr),
    }
}

/// The process polkit checks: pid, start time and uid (`pkcheck --process pid,start-time,uid`), so a reused pid or
/// another user's process is never the one checked.
pub fn subject(pid: u32, start: u64, uid: u32) -> String {
    format!("{pid},{start},{uid}")
}

/// The start time field of `/proc/<pid>/stat` (field 22, counted after the command name, which may hold spaces and
/// parentheses). With the pid it names this process exactly, so polkit can't check a reused pid.
pub fn start_time(stat: &str) -> Option<u64> {
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(19)?.parse().ok()
}

#[cfg(target_os = "linux")]
pub fn authenticate() -> Result<(), String> {
    use std::path::Path;
    use std::process::{Command, Stdio};

    if !Path::new(PKCHECK).is_file() {
        return Err(refused("polkit is not installed, so there is no system password prompt"));
    }
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let Some(start) = start_time(&stat) else {
        return Err(refused("loom could not name its own process to polkit"));
    };
    // SAFETY: getuid takes nothing and cannot fail.
    let subject = subject(std::process::id(), start, unsafe { libc::getuid() });
    let pkcheck = |interactive: bool| {
        let mut cmd = Command::new(PKCHECK);
        cmd.args(["--action-id", ACTION, "--process", &subject]);
        if interactive {
            cmd.arg("--allow-user-interaction");
        }
        cmd.env_clear()
            .envs(crate::plain_env(&["LANG", "LC_ALL", "LC_MESSAGES"]))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
    };
    match pkcheck(false).ok().and_then(|child| crate::finish(child, crate::ANSWER_WITHIN)) {
        Some(out) => silent_verdict(out.status.code(), &String::from_utf8_lossy(&out.stderr))?,
        None => return Err(refused("polkit could not be started")),
    }
    let mut agent = terminal_agent(&subject);
    let checked = pkcheck(true);
    let out = match checked {
        Ok(child) => crate::finish(child, crate::ANSWER_WITHIN),
        Err(_) => {
            stop(&mut agent);
            return Err(refused("polkit could not be started"));
        }
    };
    stop(&mut agent);
    match out {
        Some(out) => verdict(out.status.code(), &String::from_utf8_lossy(&out.stderr)),
        None => verdict(None, ""),
    }
}

#[cfg(target_os = "linux")]
fn stop(agent: &mut Option<std::process::Child>) {
    if let Some(mut a) = agent.take() {
        let _ = a.kill();
        let _ = a.wait();
    }
}

/// Starts `pkttyagent` for this process unless an agent already serves it (`--fallback`), and waits until it is
/// registered (it closes the notify descriptor), so `pkcheck` finds it. It prompts on the controlling terminal. None
/// when it isn't installed; `pkcheck` then relies on a desktop agent, or refuses.
#[cfg(target_os = "linux")]
fn terminal_agent(subject: &str) -> Option<std::process::Child> {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    if !std::path::Path::new(PKTTYAGENT).is_file() {
        return None;
    }
    let (mut ready, notify) = std::io::pipe().ok()?;
    let fd = notify.as_raw_fd();
    let mut cmd = Command::new(PKTTYAGENT);
    cmd.args(["--process", subject, "--fallback", "--notify-fd", "3"])
        .env_clear()
        .envs(crate::plain_env(&["LANG", "LC_ALL", "LC_MESSAGES", "TERM"]))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: between fork and exec the child only moves the notify pipe to descriptor 3 (dup2 and fcntl are
    // async-signal-safe); dup2 leaves the copy open across exec.
    unsafe {
        cmd.pre_exec(move || {
            let ok = if fd == 3 {
                let flags = libc::fcntl(3, libc::F_GETFD);
                flags >= 0 && libc::fcntl(3, libc::F_SETFD, flags & !libc::FD_CLOEXEC) >= 0
            } else {
                libc::dup2(fd, 3) >= 0
            };
            if ok { Ok(()) } else { Err(std::io::Error::last_os_error()) }
        });
    }
    let child = cmd.spawn().ok();
    drop(cmd);
    drop(notify);
    // EOF once the agent registered (or gave up and exited): either way pkcheck can go.
    let mut sink = [0u8; 64];
    while matches!(ready.read(&mut sink), Ok(n) if n > 0) {}
    child
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On a real Linux machine without a terminal (CI runs it with `--ignored`, the policy installed): the whole path
    /// runs (the process named to polkit, the terminal agent, pkcheck) and refuses. With `OWNER_PROOF_POLICY=installed`
    /// polkit must have known the action.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "runs the real pkcheck"]
    fn without_a_terminal_polkit_refuses() {
        let why = authenticate().unwrap_err();
        eprintln!("polkit: {why}");
        assert!(why.contains("on the board"), "{why}");
        if std::env::var("OWNER_PROOF_POLICY").is_ok_and(|v| v == "installed") {
            assert!(!why.contains("not installed") && !why.contains("could not"), "{why}");
        }
    }

    #[test]
    fn only_an_authorised_check_passes() {
        assert_eq!(verdict(Some(0), ""), Ok(()));
        for code in [Some(1), Some(2), Some(3), Some(4), Some(126), Some(127), None] {
            let r = verdict(code, "").unwrap_err();
            assert!(r.contains("nothing was done") && r.contains("on the board"), "{code:?}: {r}");
        }
    }

    #[test]
    fn each_refusal_says_why_in_plain_words() {
        assert!(verdict(Some(1), "").unwrap_err().contains("password prompt said no"));
        assert!(verdict(Some(2), "").unwrap_err().contains("found no agent"));
        assert!(verdict(Some(3), "").unwrap_err().contains("prompt was closed"));
        assert!(verdict(None, "").unwrap_err().contains("timed out"));
        assert!(verdict(Some(127), "boom").unwrap_err().contains("polkit could not check you"));
    }

    #[test]
    fn a_missing_action_says_how_to_install_it() {
        let stderr = "Error checking for authorization org.loom.owner-proof: GDBus.Error:org.freedesktop.PolicyKit1.\
                      Error.Failed: Action org.loom.owner-proof is not registered";
        assert!(verdict(Some(127), stderr).unwrap_err().contains("polkit action is not installed"));
    }

    /// CER-658: the check before any prompt goes on only when polkit needs the person; a silent yes refuses.
    #[test]
    fn a_silent_yes_refuses_and_only_a_needed_prompt_goes_on() {
        assert_eq!(silent_verdict(Some(2), ""), Ok(()));
        let yes = silent_verdict(Some(0), "").unwrap_err();
        assert!(yes.contains("without asking you") && yes.contains("on the board"), "{yes}");
        for code in [Some(1), Some(3), Some(127), None] {
            assert!(silent_verdict(code, "").unwrap_err().contains("on the board"), "{code:?}");
        }
    }

    #[test]
    fn the_subject_names_pid_start_time_and_uid() {
        assert_eq!(subject(4242, 987654, 1000), "4242,987654,1000");
    }

    #[test]
    fn the_start_time_survives_odd_command_names() {
        let tail = "S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 987654 20 21";
        assert_eq!(start_time(&format!("4242 (loom) {tail}")), Some(987654));
        assert_eq!(start_time(&format!("4242 (a) b (c)) {tail}")), Some(987654));
        assert_eq!(start_time("4242 (loom) S 1 2"), None);
        assert_eq!(start_time(""), None);
    }

    #[test]
    fn the_programs_are_fixed_paths() {
        assert!(PKCHECK.starts_with('/') && PKTTYAGENT.starts_with('/'));
        assert!(ACTION.chars().all(|c| c.is_ascii_lowercase() || c == '.' || c == '-'));
    }

    #[test]
    fn the_shipped_policy_declares_the_action_for_the_users_own_password() {
        let policy = include_str!("../org.loom.owner-proof.policy");
        assert!(policy.contains(&format!("<action id=\"{ACTION}\">")));
        assert_eq!(policy.matches("<allow_any>auth_self</allow_any>").count(), 1);
        assert_eq!(policy.matches("<allow_inactive>auth_self</allow_inactive>").count(), 1);
        assert_eq!(policy.matches("<allow_active>auth_self</allow_active>").count(), 1);
        assert!(!policy.contains("keep"), "every owner act asks again");
    }
}
