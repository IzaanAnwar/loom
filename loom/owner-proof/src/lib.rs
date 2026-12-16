//! Owner proof outside macOS (CER-651, D-648): an owner act from the terminal asks the operating system's own check
//! of the person at the keyboard, the way loom asks for Touch ID on a Mac.
//!
//! - Windows: Windows Hello (fingerprint, face or PIN), through the WinRT `UserConsentVerifier`.
//! - Linux under WSL: the same Windows Hello check, through Windows PowerShell at its fixed path on the Windows drive.
//! - Linux: polkit's prompt for the user's own password (`pkcheck`, with a terminal agent when no desktop one runs).
//!
//! Only a process with a terminal asks; anything missing or declined refuses with a pointer to the board, which proves
//! the owner by its signed-in cookie instead.

pub mod hello;
pub mod polkit;
#[cfg(windows)]
mod windows;
pub mod wsl;

/// Where an owner act still works when the terminal check can't be done.
pub const BOARD: &str = "the owner can do it on the board instead";

/// The refusal every platform gives: what went wrong, that nothing happened, and where to go.
pub fn refused(why: &str) -> String {
    format!("the owner was not confirmed ({why}); nothing was done, and {BOARD}")
}

/// The device only a process with a terminal can open: the controlling terminal on Unix, the console on Windows. An
/// agent's shell has neither (it runs in its own session, or without a console), so it never gets a dialog.
pub const TERMINAL: &str = if cfg!(windows) { "CONIN$" } else { "/dev/tty" };

/// The process has a terminal: someone at a keyboard could have typed this. On Windows the console must also be the
/// process's own input and have a window (CER-658): an agent's shell reads a pipe, and a console made without a window
/// can still open `CONIN$`, but nobody types into either.
pub fn at_terminal() -> bool {
    #[cfg(windows)]
    {
        typed_at_console(windows::stdin_is_console(), windows::console_has_window()) && opens(TERMINAL)
    }
    #[cfg(not(windows))]
    {
        opens(TERMINAL)
    }
}

/// Windows: a person types at this console only when stdin is the console itself (not a pipe or a file) and the
/// console has a window (a console made with `CREATE_NO_WINDOW` has none; a terminal's pseudo console has one).
pub fn typed_at_console(stdin_is_console: bool, has_window: bool) -> bool {
    stdin_is_console && has_window
}

fn opens(device: &str) -> bool {
    // The console input buffer is opened for reading and writing, as Windows documents for CONIN$.
    std::fs::OpenOptions::new().read(true).write(cfg!(windows)).open(device).is_ok()
}

/// The check this system asks for, in the owner's words.
pub fn check_name() -> &'static str {
    #[cfg(windows)]
    {
        "Windows Hello"
    }
    #[cfg(target_os = "linux")]
    {
        if wsl::powershell().is_some() { "Windows Hello" } else { "your system password prompt" }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        "a system check"
    }
}

/// Whether this system's check shows `reason` to the person exactly as given: Windows Hello does; polkit shows its
/// policy's fixed message instead, and Windows PowerShell under WSL keeps only plain characters (`wsl::plain`).
pub fn shows_reason(reason: &str) -> bool {
    #[cfg(windows)]
    {
        let _ = reason;
        true
    }
    #[cfg(target_os = "linux")]
    {
        wsl::powershell().is_some() && wsl::shows(reason)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = reason;
        false
    }
}

/// Why `shows_reason` is false here, for the refusal: where the owner goes instead.
pub fn unshown_why() -> &'static str {
    #[cfg(target_os = "linux")]
    {
        if wsl::powershell().is_some() {
            return "Windows Hello under WSL shows only letters, digits, spaces and .,:- so gate and config \
                    confirmations always go to the board";
        }
        "polkit shows its own fixed message, not loom's"
    }
    #[cfg(not(target_os = "linux"))]
    {
        "this system can't show loom's words"
    }
}

/// CER-775: the desktop app's main window, which owns Windows Hello's dialog when the process has no console (a
/// windowed app never has one). 0 means none. Set once the window exists; the dialog then opens in front of the app.
static OWNER_WINDOW: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Names the window the system check's dialog belongs to (a Win32 HWND on Windows; kept but unused elsewhere).
pub fn set_owner_window(window: isize) {
    OWNER_WINDOW.store(window, std::sync::atomic::Ordering::SeqCst);
}

/// The window set with `set_owner_window`, if any.
pub fn owner_window() -> Option<isize> {
    match OWNER_WINDOW.load(std::sync::atomic::Ordering::SeqCst) {
        0 => None,
        window => Some(window),
    }
}

/// Asks this system's check once; Ok only when the person passed it.
pub fn authenticate(reason: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::authenticate(reason)
    }
    #[cfg(target_os = "linux")]
    {
        match wsl::powershell() {
            Some(powershell) => wsl::authenticate(powershell, reason),
            None => polkit::authenticate(),
        }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = reason;
        Err(refused("this system has no check loom can ask"))
    }
}

/// Runs a child to its end or kills it at the deadline (`None`): a prompt nobody answers must not hold loom forever.
#[cfg(target_os = "linux")]
fn finish(mut child: std::process::Child, within: std::time::Duration) -> Option<std::process::Output> {
    use std::io::Read;
    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < within => std::thread::sleep(std::time::Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_end(&mut stdout);
    }
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_end(&mut stderr);
    }
    Some(std::process::Output { status, stdout, stderr })
}

/// How long the owner has to answer, as on macOS.
#[cfg(target_os = "linux")]
const ANSWER_WITHIN: std::time::Duration = std::time::Duration::from_secs(120);

/// The environment a system check runs with: language and terminal only. Nothing the caller's environment says can
/// point the check at another bus, program or module.
#[cfg(target_os = "linux")]
fn plain_env(keep: &[&str]) -> Vec<(String, String)> {
    keep.iter().filter_map(|k| std::env::var(k).ok().map(|v| ((*k).to_string(), v))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_says_nothing_was_done_and_points_to_the_board() {
        let r = refused("Windows Hello was cancelled");
        assert_eq!(
            r,
            "the owner was not confirmed (Windows Hello was cancelled); nothing was done, and the owner can do it on \
             the board instead"
        );
    }

    #[test]
    fn a_device_that_does_not_open_is_no_terminal() {
        assert!(!opens(if cfg!(windows) { r"\\.\no-such-console" } else { "/no/such/tty" }));
    }

    /// CER-658: an agent's process on Windows (stdin a pipe, or a console without a window) is no person at a console,
    /// whatever `CONIN$` says.
    #[test]
    fn only_stdin_on_a_console_with_a_window_is_typed_at() {
        assert!(typed_at_console(true, true));
        assert!(!typed_at_console(false, true), "stdin is a pipe");
        assert!(!typed_at_console(true, false), "a hidden console");
        assert!(!typed_at_console(false, false));
    }

    /// CER-775: the desktop app names its window once; 0 clears it.
    #[test]
    fn the_owner_window_is_kept_until_cleared() {
        set_owner_window(0x1234);
        assert_eq!(owner_window(), Some(0x1234));
        set_owner_window(0);
        assert_eq!(owner_window(), None);
    }

    #[test]
    fn the_terminal_is_the_platform_device() {
        assert_eq!(TERMINAL, if cfg!(windows) { "CONIN$" } else { "/dev/tty" });
    }

    /// CER-745 review M2: polkit shows its policy's fixed message, so a check that can't carry loom's words for the
    /// act is never used to confirm one.
    #[cfg(not(windows))]
    #[test]
    fn polkit_and_other_systems_cant_show_the_reason() {
        #[cfg(target_os = "linux")]
        let polkit = wsl::powershell().is_none();
        #[cfg(not(target_os = "linux"))]
        let polkit = true;
        if polkit {
            assert!(!shows_reason("approve the prod gate D-1"));
        }
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    #[test]
    fn another_system_refuses_with_the_board() {
        let r = authenticate("confirm").unwrap_err();
        assert!(r.contains("on the board"), "{r}");
    }
}
