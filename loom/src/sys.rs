//! What differs between Unix and Windows, in one place: private files, process groups, whether a process
//! is alive, the process table, the account's home, hidden terminal input and random bytes. On macOS and Linux each
//! helper does exactly what loom did before; on Windows it does the nearest thing the system offers.

use std::collections::HashMap;
use std::fs::{DirBuilder, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Opens a file only its owner can read and write (0600). On Windows, which has no mode at open, `open_private`
/// sets the access list right after; use it for anything secret.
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

/// Opens `path` as a file only its owner can read and write: 0600 on Unix; on Windows an access list naming
/// only this user, set before anything is written to it.
pub fn open_private(o: &mut OpenOptions, path: &Path) -> std::io::Result<std::fs::File> {
    let f = private_file(o).open(path)?;
    #[cfg(windows)]
    if let Err(e) = owner_only(path, false) {
        // Nothing was written yet: an empty file left with the folder's access would be taken as made next time.
        if f.metadata().is_ok_and(|m| m.len() == 0) {
            drop(f);
            let _ = std::fs::remove_file(path);
        }
        return Err(e);
    }
    Ok(f)
}

/// Creates folders only their owner can enter (0700). On Windows `make_private_dir` sets the access list after.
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

/// Creates `dir` and any missing parents; the folder itself, when this made it, only its owner can enter (0700, or
/// on Windows `make_private_dir`'s access list). A folder that was already there keeps its access.
pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let existed = dir.is_dir();
    private_dir(DirBuilder::new().recursive(true)).create(dir)?;
    #[cfg(windows)]
    if !existed {
        make_private_dir(dir)?;
    }
    let _ = existed;
    Ok(())
}

/// Makes an existing file 0600; on Windows, an access list naming only this user.
pub fn make_private(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
    }
    #[cfg(windows)]
    {
        owner_only(path, false)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Ok(())
    }
}

/// Makes an existing folder 0700; on Windows, an access list naming only this user that what is made in it inherits
/// (LOOM-661).
pub fn make_private_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(windows)]
    {
        owner_only(path, true)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Ok(())
    }
}

/// The access list of a private file or folder on Windows: full access for this user alone, with the
/// entries inherited from above cut (a data dir outside the profile, say `C:\loom`, would otherwise let every local
/// account read it). A folder passes the entry down to files and folders made in it.
#[cfg(windows)]
fn owner_only(path: &Path, folder: bool) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{
        DACL_SECURITY_INFORMATION, GetTokenInformation, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
        SetFileSecurityW, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::{PCWSTR, PWSTR};

    let fail = |what: &str| std::io::Error::other(format!("cannot make {} private: {what}", path.display()));
    // SAFETY: the token handle is closed, and the two LocalAlloc'd results freed, before returning; the token's user
    // is read from a buffer of the size GetTokenInformation asked for, aligned for TOKEN_USER; both wide strings
    // end in a nul and outlive the calls that read them.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).map_err(|_| fail("no process token"))?;
        let mut len = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(std::mem::size_of::<TOKEN_USER>().div_ceil(8))];
        let got = GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr().cast()), len, &mut len);
        let _ = CloseHandle(token);
        got.map_err(|_| fail("no user in the process token"))?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut sid).map_err(|_| fail("no user id"))?;
        let sid_text = sid.to_string().unwrap_or_default();
        let _ = LocalFree(Some(HLOCAL(sid.0.cast())));
        if sid_text.is_empty() {
            return Err(fail("no user id"));
        }
        let sddl: Vec<u16> = owner_only_sddl(&sid_text, folder).encode_utf16().chain([0]).collect();
        let mut sd = PSECURITY_DESCRIPTOR(std::ptr::null_mut());
        ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(sddl.as_ptr()), SDDL_REVISION_1, &mut sd, None)
            .map_err(|_| fail("the access list was refused"))?;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let what = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
        let set = SetFileSecurityW(PCWSTR(wide.as_ptr()), what, sd);
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        set.ok().map_err(|_| fail("the system refused the access list"))
    }
}

/// The access list as SDDL: protected (`P`, nothing inherited), one allow entry of full file access (`FA`) for the
/// user's SID, inherited by objects and containers (`OICI`) when it is a folder's.
#[cfg_attr(not(windows), allow(dead_code))]
fn owner_only_sddl(sid: &str, folder: bool) -> String {
    let inherit = if folder { "OICI" } else { "" };
    format!("D:P(A;{inherit};FA;;;{sid})")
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
/// The exact arguments process `pid` was started with, unescaped; `None` where the system doesn't say.
pub fn process_argv(pid: u32) -> Option<Vec<String>> {
    #[cfg(target_os = "macos")]
    {
        macos_argv(pid)
    }
    #[cfg(target_os = "linux")]
    {
        let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        Some(nul_separated(raw.strip_suffix(&[0]).unwrap_or(&raw), usize::MAX))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = pid;
        None
    }
}

/// `KERN_PROCARGS2`: the argument count, the executable's path, padding, then the arguments, each NUL-ended.
#[cfg(target_os = "macos")]
fn macos_argv(pid: u32) -> Option<Vec<String>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, i32::try_from(pid).ok()?];
    let mut size: libc::size_t = 0;
    let null = std::ptr::null_mut();
    // SAFETY: a size query: the kernel writes only `size`.
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, null, &mut size, null, 0) } != 0 {
        return None;
    }
    let mut buf = vec![0u8; size];
    // SAFETY: `buf` holds `size` bytes; the kernel writes at most that many and sets `size` to what it wrote.
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut size, null, 0) } != 0 {
        return None;
    }
    buf.truncate(size);
    let argc = usize::try_from(i32::from_ne_bytes(buf.get(..4)?.try_into().ok()?)).ok()?;
    let after_path = &buf[4 + buf[4..].iter().position(|b| *b == 0)?..];
    let args = &after_path[after_path.iter().position(|b| *b != 0)?..];
    Some(nul_separated(args, argc))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn nul_separated(raw: &[u8], most: usize) -> Vec<String> {
    raw.split(|b| *b == 0).take(most).map(|a| String::from_utf8_lossy(a).into_owned()).collect()
}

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

/// A secret from stdin, without its line end: all of a pipe or a file; typed at a terminal, one line after `prompt`,
/// not shown, so it stays out of the scrollback. The echo comes back even on error.
pub fn read_secret(prompt: &str) -> std::io::Result<String> {
    use std::io::{IsTerminal, Read};
    let mut stdin = std::io::stdin().lock();
    let mut value = String::new();
    if stdin.is_terminal() {
        value = ask_hidden(prompt, Quiet::new, &mut stdin)?;
    } else {
        stdin.read_to_string(&mut value)?;
    }
    value.truncate(value.trim_end_matches(['\n', '\r']).len());
    Ok(value)
}

/// One line typed at a terminal that `hide` keeps from showing it; nothing is asked when it can't.
fn ask_hidden(
    prompt: &str,
    hide: impl FnOnce() -> std::io::Result<Quiet>,
    typed: &mut impl std::io::BufRead,
) -> std::io::Result<String> {
    // Echo goes off before the prompt shows: whoever answers it at once isn't shown either.
    let _quiet = hide().map_err(|e| {
        std::io::Error::new(
            e.kind(),
            format!("this terminal can't hide what is typed ({e}), so nothing was asked: use another terminal"),
        )
    })?;
    eprint!("{prompt} (not shown, Enter ends it): ");
    let mut value = String::new();
    let read = typed.read_line(&mut value);
    crate::errln!();
    read?;
    Ok(value)
}

/// Terminal echo off for as long as it lives. On Unix a signal that ends the program (Ctrl-C) puts it back first.
struct Quiet {
    #[cfg(unix)]
    handlers: [(libc::c_int, libc::sighandler_t); 4],
    #[cfg(windows)]
    saved: windows::Win32::System::Console::CONSOLE_MODE,
}

/// The terminal's settings before echo went off, for `Quiet` and its signal handler.
#[cfg(unix)]
static SHOWN: std::sync::OnceLock<libc::termios> = std::sync::OnceLock::new();

/// Puts echo back, then lets the signal end the program as it would have.
#[cfg(unix)]
extern "C" fn show_and_end(signal: libc::c_int) {
    // SAFETY: tcsetattr, signal and raise may be called from a handler, and the settings were stored before it was
    // installed. The raised signal arrives once this returns.
    unsafe {
        if let Some(shown) = SHOWN.get() {
            libc::tcsetattr(0, libc::TCSANOW, shown);
        }
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
}

impl Quiet {
    fn new() -> std::io::Result<Quiet> {
        #[cfg(unix)]
        {
            let last_error = std::io::Error::last_os_error;
            // SAFETY: termios is plain data; tcgetattr fills it and Drop restores the same settings.
            let mut now: libc::termios = unsafe { std::mem::zeroed() };
            if unsafe { libc::tcgetattr(0, &mut now) } != 0 {
                return Err(last_error());
            }
            let mut hidden = *SHOWN.get_or_init(|| now);
            let show = show_and_end as extern "C" fn(libc::c_int) as libc::sighandler_t;
            // SAFETY: the handler only calls what a handler may; Drop puts the previous ones back.
            let handlers = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT].map(|signal| unsafe {
                let before = libc::signal(signal, show);
                if before == libc::SIG_IGN {
                    libc::signal(signal, before);
                }
                (signal, before)
            });
            let quiet = Quiet { handlers };
            hidden.c_lflag &= !libc::ECHO;
            if unsafe { libc::tcsetattr(0, libc::TCSANOW, &hidden) } != 0 {
                return Err(last_error());
            }
            Ok(quiet)
        }
        #[cfg(windows)]
        {
            use windows::Win32::System::Console::{
                CONSOLE_MODE, ENABLE_ECHO_INPUT, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode,
            };
            // SAFETY: the standard input handle is the process's own; the mode is restored in Drop.
            unsafe {
                let h = GetStdHandle(STD_INPUT_HANDLE)?;
                let mut saved = CONSOLE_MODE(0);
                GetConsoleMode(h, &mut saved)?;
                SetConsoleMode(h, CONSOLE_MODE(saved.0 & !ENABLE_ECHO_INPUT.0))?;
                Ok(Quiet { saved })
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            Err(std::io::ErrorKind::Unsupported.into())
        }
    }
}

impl Drop for Quiet {
    fn drop(&mut self) {
        #[cfg(unix)]
        // SAFETY: restores the settings tcgetattr read and the handlers `new` replaced.
        unsafe {
            if let Some(shown) = SHOWN.get() {
                libc::tcsetattr(0, libc::TCSANOW, shown);
            }
            for (signal, before) in self.handlers {
                libc::signal(signal, before);
            }
        }
        #[cfg(windows)]
        {
            use windows::Win32::System::Console::{GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode};
            // SAFETY: restores the mode GetConsoleMode read on the same handle.
            unsafe {
                if let Ok(h) = GetStdHandle(STD_INPUT_HANDLE) {
                    let _ = SetConsoleMode(h, self.saved);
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

    /// A process's arguments read back exactly as it was started.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_process_reads_back_its_own_arguments() {
        assert_eq!(process_argv(std::process::id()), Some(std::env::args().collect::<Vec<_>>()));
    }

    /// A terminal that can't turn its echo off would show the secret as it is typed, so nothing is asked or read.
    #[test]
    fn a_secret_is_not_asked_for_where_it_would_show() {
        let mut typed = std::io::Cursor::new(b"s3cr3t\n".to_vec());
        let shows = || Err(std::io::Error::other("no echo control"));
        let e = ask_hidden("The value", shows, &mut typed).unwrap_err().to_string();
        assert!(e.contains("can't hide what is typed (no echo control)"), "{e}");
        assert_eq!(typed.position(), 0, "nothing was read");
    }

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

    /// A private file is 0600 on Unix and, on Windows, readable through an access list naming its user.
    #[test]
    fn open_private_makes_a_file_its_owner_can_use() {
        let dir = std::env::temp_dir().join(format!("loom-sys-open-private-{}", std::process::id()));
        let sub = dir.join("made");
        create_private_dir(&sub).unwrap();
        let p = sub.join("secret");
        {
            use std::io::Write;
            let mut f = open_private(OpenOptions::new().write(true).create_new(true), &p).unwrap();
            f.write_all(b"s3cret").unwrap();
        }
        assert_eq!(std::fs::read(&p).unwrap(), b"s3cret", "the owner still reads it");
        make_private(&p).unwrap();
        make_private_dir(&sub).unwrap();
        std::fs::write(&p, b"again").unwrap();
        if cfg!(unix) {
            assert_eq!(mode(&std::fs::metadata(&p).unwrap()), Some(0o600));
            assert_eq!(mode(&std::fs::metadata(&sub).unwrap()), Some(0o700));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_windows_access_list_names_only_the_user() {
        assert_eq!(owner_only_sddl("S-1-5-21-1-2-3-1001", false), "D:P(A;;FA;;;S-1-5-21-1-2-3-1001)");
        assert_eq!(owner_only_sddl("S-1-5-21-1-2-3-1001", true), "D:P(A;OICI;FA;;;S-1-5-21-1-2-3-1001)");
    }

    #[test]
    fn executables_are_recognised() {
        let me = std::env::current_exe().unwrap();
        assert!(executable(&me), "{}", me.display());
        assert!(!executable(Path::new("/no/such/loom")));
        assert_eq!(exe_name("loom"), if cfg!(windows) { "loom.exe" } else { "loom" });
    }
}

/// Minutes east of UTC at `unix_secs` in this computer's time zone, with that date's daylight-saving rule (Today's
/// day starts at local midnight). Zero when the zone can't be read.
pub fn local_offset_minutes(unix_secs: i64) -> i16 {
    #[cfg(unix)]
    {
        let at: libc::time_t = unix_secs;
        // SAFETY: localtime_r is thread-safe and writes only into `tm`, which outlives the call.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if unsafe { libc::localtime_r(&at, &mut tm) }.is_null() {
            return 0;
        }
        i16::try_from(tm.tm_gmtoff / 60).unwrap_or(0)
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
        use windows::Win32::System::Time::{
            FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
        };
        // FILETIME counts 100-nanosecond ticks since 1601-01-01.
        const TICKS_PER_SEC: i64 = 10_000_000;
        const UNIX_EPOCH_SECS: i64 = 11_644_473_600;
        let Some(utc_ticks) = unix_secs.checked_add(UNIX_EPOCH_SECS).and_then(|s| s.checked_mul(TICKS_PER_SEC)) else {
            return 0;
        };
        let file = FILETIME { dwLowDateTime: utc_ticks as u32, dwHighDateTime: (utc_ticks >> 32) as u32 };
        let (mut utc, mut local, mut back) = (SYSTEMTIME::default(), SYSTEMTIME::default(), FILETIME::default());
        // SAFETY: each call reads and writes only the locals it is given, which outlive it.
        let converted = unsafe {
            FileTimeToSystemTime(&file, &mut utc).is_ok()
                && SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_ok()
                && SystemTimeToFileTime(&local, &mut back).is_ok()
        };
        if !converted {
            return 0;
        }
        let local_ticks = (i64::from(back.dwHighDateTime) << 32) | i64::from(back.dwLowDateTime);
        i16::try_from((local_ticks - utc_ticks) / (60 * TICKS_PER_SEC)).unwrap_or(0)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = unix_secs;
        0
    }
}
