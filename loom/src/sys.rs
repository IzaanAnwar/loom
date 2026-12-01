//! What differs between Unix and Windows (CER-652), in one place: private files, process groups, whether a process
//! is alive, the process table, the account's home, hidden terminal input and random bytes. On macOS and Linux each
//! helper does exactly what loom did before; on Windows it does the nearest thing the system offers.

use std::collections::HashMap;
use std::fs::{DirBuilder, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Opens a file only its owner can read and write (0600). On Windows the user's own profile folders already keep
/// other accounts out, and a new file inherits that.
pub fn private_file(o: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600)
    }
    #[cfg(not(unix))]
    {
        o
    }
}

/// Creates folders only their owner can enter (0700); on Windows they inherit the profile's access.
pub fn private_dir(b: &mut DirBuilder) -> &mut DirBuilder {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700)
    }
    #[cfg(not(unix))]
    {
        b
    }
}

/// Makes an existing file 0600 (a no-op on Windows, see `private_file`).
pub fn make_private(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// Makes an existing folder 0700 (a no-op on Windows).
pub fn make_private_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// The file's permission bits (`0o777` mask) on Unix; `None` on Windows, which has none.
pub fn mode(meta: &std::fs::Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(meta.permissions().mode() & 0o777)
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

/// A file the system would run: any execute bit on Unix, an `.exe` on Windows.
pub fn executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    #[cfg(unix)]
    {
        meta.is_file() && mode(&meta).is_some_and(|m| m & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        meta.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"))
    }
}

/// The program's file name as `PATH` holds it (`loom`, or `loom.exe` on Windows).
pub fn exe_name(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

/// Starts the child in a group of its own, so signals (or Ctrl+C) aimed at loom don't reach it and it can be stopped
/// as a whole.
pub fn own_group(cmd: &mut Command) -> &mut Command {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0)
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// CREATE_NEW_PROCESS_GROUP.
        const NEW_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(NEW_GROUP)
    }
    #[cfg(not(any(unix, windows)))]
    {
        cmd
    }
}

/// Stops the group a child started with `own_group` leads, with `signal` on Unix; Windows ends the whole tree.
pub fn stop_group(pid: u32, signal: i32) {
    #[cfg(unix)]
    {
        // SAFETY: kill(2) on a process group id; a stale id is harmless (ESRCH).
        unsafe { libc::kill(-(pid as libc::pid_t), signal) };
    }
    #[cfg(windows)]
    {
        let _ = signal;
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

/// The signal that kills outright (`SIGKILL`); Windows ends a tree the same way whatever is asked.
pub const KILL: i32 = {
    #[cfg(unix)]
    {
        libc::SIGKILL
    }
    #[cfg(not(unix))]
    {
        9
    }
};

/// Whether a process with this id exists (owned by anyone).
pub fn alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: kill(2) with signal 0 only checks that the process exists.
        let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
        r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        // SAFETY: the handle is closed before returning; GetExitCodeProcess writes one u32.
        unsafe {
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
            let mut code = 0u32;
            let running = GetExitCodeProcess(h, &mut code).is_ok() && code == STILL_ACTIVE.0 as u32;
            let _ = CloseHandle(h);
            running
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        false
    }
}

/// pid → (parent pid, program): `ps` on Unix (`args` picks the column: `comm` for the program name, `args` for the
/// whole command line); the system's process snapshot on Windows, which names the program only.
pub fn process_table(args: bool) -> Option<HashMap<u32, (u32, String)>> {
    #[cfg(unix)]
    {
        let col = if args { "pid=,ppid=,args=" } else { "pid=,ppid=,comm=" };
        let mut cmd = Command::new("ps");
        cmd.arg("-A");
        if args {
            cmd.arg("-ww");
        }
        let out = cmd.args(["-o", col]).output().ok()?;
        out.status.success().then(|| parse_ps(&String::from_utf8_lossy(&out.stdout)))
    }
    #[cfg(windows)]
    {
        let _ = args;
        windows_table()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = args;
        None
    }
}

/// `ps` rows: pid → (ppid, comm); comm may contain spaces.
pub fn parse_ps(text: &str) -> HashMap<u32, (u32, String)> {
    let mut table = HashMap::new();
    for line in text.lines() {
        let line = line.trim_start();
        let Some((pid, rest)) = line.split_once(char::is_whitespace) else { continue };
        let rest = rest.trim_start();
        let Some((ppid, comm)) = rest.split_once(char::is_whitespace) else { continue };
        if let (Ok(pid), Ok(ppid)) = (pid.parse(), ppid.parse()) {
            table.insert(pid, (ppid, comm.trim().to_string()));
        }
    }
    table
}

#[cfg(windows)]
fn windows_table() -> Option<HashMap<u32, (u32, String)>> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    let mut table = HashMap::new();
    // SAFETY: the snapshot handle is closed before returning; each entry is read after the call filled it.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut e).is_ok();
        while more {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..len]);
            let name = name.strip_suffix(".exe").map(str::to_string).unwrap_or(name);
            table.insert(e.th32ProcessID, (e.th32ParentProcessID, name));
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    Some(table)
}

/// This process's parent.
pub fn parent_pid() -> u32 {
    #[cfg(unix)]
    {
        std::os::unix::process::parent_id()
    }
    #[cfg(not(unix))]
    {
        let me = std::process::id();
        process_table(false).and_then(|t| t.get(&me).map(|(p, _)| *p)).unwrap_or(0)
    }
}

/// The account's home folder from the system, not from `HOME`: the password database on Unix, the user profile on
/// Windows.
pub fn account_home() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        // SAFETY: getpwuid returns a pointer into static storage or null; it is read once, right away.
        unsafe {
            let pw = libc::getpwuid(libc::getuid());
            if pw.is_null() || (*pw).pw_dir.is_null() {
                return None;
            }
            let dir = std::ffi::CStr::from_ptr((*pw).pw_dir).to_string_lossy().into_owned();
            (!dir.is_empty()).then(|| PathBuf::from(dir))
        }
    }
    #[cfg(not(unix))]
    {
        std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()).map(PathBuf::from)
    }
}

/// The scratch folder an agent runtime keeps for this account (`/tmp/claude-<uid>`); none on Windows.
pub fn agent_scratch() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        // SAFETY: getuid never fails.
        Some(PathBuf::from(format!("/tmp/claude-{}", unsafe { libc::getuid() })))
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// Reads one line from the terminal without showing it, as for a password; the echo comes back even on error.
pub fn read_hidden_line() -> std::io::Result<String> {
    use std::io::BufRead;
    let _quiet = Quiet::new();
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line)
}

/// Terminal echo off for as long as it lives.
struct Quiet {
    #[cfg(unix)]
    saved: Option<libc::termios>,
    #[cfg(windows)]
    saved: Option<windows::Win32::System::Console::CONSOLE_MODE>,
}

impl Quiet {
    fn new() -> Quiet {
        #[cfg(unix)]
        {
            // SAFETY: termios is plain data; tcgetattr fills it and Drop restores the same settings.
            let mut saved: libc::termios = unsafe { std::mem::zeroed() };
            if unsafe { libc::tcgetattr(0, &mut saved) } != 0 {
                return Quiet { saved: None };
            }
            let mut quiet = saved;
            quiet.c_lflag &= !libc::ECHO;
            let ok = unsafe { libc::tcsetattr(0, libc::TCSANOW, &quiet) } == 0;
            Quiet { saved: ok.then_some(saved) }
        }
        #[cfg(windows)]
        {
            use windows::Win32::System::Console::{
                CONSOLE_MODE, ENABLE_ECHO_INPUT, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode,
            };
            // SAFETY: the standard input handle is the process's own; the mode is restored in Drop.
            unsafe {
                let Ok(h) = GetStdHandle(STD_INPUT_HANDLE) else { return Quiet { saved: None } };
                let mut mode = CONSOLE_MODE(0);
                if GetConsoleMode(h, &mut mode).is_err() {
                    return Quiet { saved: None };
                }
                let ok = SetConsoleMode(h, CONSOLE_MODE(mode.0 & !ENABLE_ECHO_INPUT.0)).is_ok();
                Quiet { saved: ok.then_some(mode) }
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            Quiet {}
        }
    }
}

impl Drop for Quiet {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(saved) = &self.saved {
            // SAFETY: restores the settings tcgetattr read.
            unsafe { libc::tcsetattr(0, libc::TCSANOW, saved) };
        }
        #[cfg(windows)]
        if let Some(mode) = self.saved {
            use windows::Win32::System::Console::{GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode};
            // SAFETY: restores the mode GetConsoleMode read on the same handle.
            unsafe {
                if let Ok(h) = GetStdHandle(STD_INPUT_HANDLE) {
                    let _ = SetConsoleMode(h, mode);
                }
            }
        }
    }
}

/// `buf` filled with random bytes from the system.
pub fn random(buf: &mut [u8]) -> std::io::Result<()> {
    getrandom::fill(buf).map_err(|e| std::io::Error::other(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ps_rows_with_spaces_in_comm() {
        let t = parse_ps(
            "  659     1 /Applications/Ghostty.app/Contents/MacOS/ghostty\n 1321   965 claude\n80679  1321 /Applications/My App/x\n",
        );
        assert_eq!(t[&1321], (965, "claude".to_string()));
        assert_eq!(t[&80679].1, "/Applications/My App/x");
    }

    #[test]
    fn this_process_is_alive_and_in_the_table() {
        let me = std::process::id();
        assert!(alive(me));
        if let Some(t) = process_table(false) {
            assert_eq!(t.get(&me).map(|(p, _)| *p), Some(parent_pid()));
        }
    }

    #[test]
    fn random_bytes_differ() {
        let (mut a, mut b) = ([0u8; 16], [0u8; 16]);
        random(&mut a).unwrap();
        random(&mut b).unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn a_private_file_is_owner_only_on_unix() {
        let dir = std::env::temp_dir().join(format!("loom-sys-private-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("f");
        private_file(OpenOptions::new().write(true).create(true)).open(&p).unwrap();
        let m = mode(&std::fs::metadata(&p).unwrap());
        assert_eq!(m, if cfg!(unix) { Some(0o600) } else { None });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn executables_are_recognised() {
        let me = std::env::current_exe().unwrap();
        assert!(executable(&me), "{}", me.display());
        assert!(!executable(Path::new("/no/such/loom")));
        assert_eq!(exe_name("loom"), if cfg!(windows) { "loom.exe" } else { "loom" });
    }
}
