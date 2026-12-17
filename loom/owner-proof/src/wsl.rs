//! Linux under WSL: Windows owns the fingerprint reader, camera and PIN, so loom asks Windows Hello through Windows
//! PowerShell at its fixed path on the Windows drive (never a PATH lookup). The script is fixed; the only text put
//! into it is the reason, cut to plain characters so it can never end the quoted string. It runs with an empty
//! environment apart from WSL's own interop socket, and it prints what Windows Hello answered.

use base64::Engine;

use crate::{hello, refused};

/// Windows PowerShell 5.1, which ships with Windows and can call WinRT.
pub const POWERSHELL: &str = "/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe";

/// The kernel WSL runs says so in its release (`/proc/sys/kernel/osrelease`, for example `5.15.153.1-microsoft-
/// standard-WSL2`).
pub fn is_wsl_release(release: &str) -> bool {
    let r = release.to_ascii_lowercase();
    r.contains("microsoft") || r.contains("wsl")
}

/// Windows PowerShell when this Linux runs under WSL with it at the default mount.
#[cfg(target_os = "linux")]
pub fn powershell() -> Option<&'static std::path::Path> {
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").ok()?;
    let ps = std::path::Path::new(POWERSHELL);
    (is_wsl_release(&release) && ps.is_file()).then_some(ps)
}

/// The reason as PowerShell will see it: letters, digits, spaces and `.,:-` only.
pub fn plain(reason: &str) -> String {
    reason.chars().filter(|c| c.is_ascii_alphanumeric() || " .,:-".contains(*c)).collect()
}

/// The `WSL_INTEROP` value passed on to Windows PowerShell (CER-658): only WSL's own socket,
/// `/run/WSL/<digits>_interop`, and only while root owns it (`owner` gives a socket's owner), so the caller's
/// environment can't point the call at a socket of its own.
pub fn interop(value: Option<&str>, owner: impl Fn(&std::path::Path) -> Option<u32>) -> Option<String> {
    let v = value?;
    let digits = v.strip_prefix("/run/WSL/")?.strip_suffix("_interop")?;
    let shaped = !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit());
    (shaped && owner(std::path::Path::new(v)) == Some(0)).then(|| v.to_string())
}

/// The owner of the socket at `path`, not following a link; none for anything else.
#[cfg(unix)]
pub fn root_socket(path: &std::path::Path) -> Option<u32> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    std::fs::symlink_metadata(path).ok().filter(|m| m.file_type().is_socket()).map(|m| m.uid())
}

/// Whether Windows Hello under WSL shows `reason` as given: only when nothing in it is cut (CER-745 review S3).
pub fn shows(reason: &str) -> bool {
    plain(reason) == reason
}

const SCRIPT: &str = r#"$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' } | Select-Object -First 1
function Await($op, [Type]$type) { $task = $asTask.MakeGenericMethod($type).Invoke($null, @($op)); [void]$task.Wait(-1); $task.Result }
$verifier = [Windows.Security.Credentials.UI.UserConsentVerifier, Windows.Security.Credentials.UI, ContentType = WindowsRuntime]
$available = Await ($verifier::CheckAvailabilityAsync()) ([Windows.Security.Credentials.UI.UserConsentVerifierAvailability])
if ($available -ne 'Available') { "availability:$available"; exit 0 }
$result = Await ($verifier::RequestVerificationAsync('REASON')) ([Windows.Security.Credentials.UI.UserConsentVerificationResult])
"result:$result"
"#;

/// The fixed script with the plain reason in its one quoted string.
pub fn script(reason: &str) -> String {
    SCRIPT.replace("REASON", &plain(reason))
}

/// `-EncodedCommand` takes the script as base64 of UTF-16LE, so nothing in it is reparsed on the way to Windows.
pub fn encoded(script: &str) -> String {
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// What the script printed: `availability:<name>` when Windows Hello can't be shown, `result:<name>` after asking.
/// Anything else (PowerShell failed, printed nothing, or was stopped) refuses.
pub fn verdict(ran: bool, stdout: &str) -> Result<(), String> {
    let last = stdout.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let answer = |name: &str| hello::code_of(name).unwrap_or(-1);
    match last.split_once(':') {
        Some(("availability", name)) if ran => {
            hello::availability(answer(name)).and(Err(refused("Windows Hello is not available")))
        }
        Some(("result", name)) if ran => hello::verification(answer(name)),
        _ => Err(refused("Windows Hello could not be asked from WSL")),
    }
}

#[cfg(target_os = "linux")]
pub fn authenticate(powershell: &std::path::Path, reason: &str) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let child = Command::new(powershell)
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded(&script(reason))])
        .env_clear()
        .envs(interop(std::env::var("WSL_INTEROP").ok().as_deref(), root_socket).map(|v| ("WSL_INTEROP", v)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(child) = child else {
        return Err(refused("Windows PowerShell could not be started from WSL"));
    };
    match crate::finish(child, crate::ANSWER_WITHIN) {
        Some(out) => verdict(out.status.success(), &String::from_utf8_lossy(&out.stdout)),
        None => Err(refused("Windows Hello timed out")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gate and config confirmations always carry characters the cut removes ("#", "/", "(", "="), so under WSL they
    /// always go to the board; only plain text would be shown.
    #[test]
    fn a_reason_with_cut_characters_is_not_shown_as_given() {
        assert!(!shows("approve the merge gate D-12 for acme/acme-app#560 at 1234567 on CER-12 (risk high)"));
        assert!(!shows("approve the prod gate D-12 on CER-12 (risk low)"));
        assert!(!shows("change loom's owner config: agent.ancestors = []"));
        assert!(shows("confirm an owner action in loom"));
    }

    /// CER-658: only WSL's own interop socket, owned by root, is passed on.
    #[test]
    fn only_wsls_root_owned_interop_socket_is_passed_on() {
        let root = |_: &std::path::Path| Some(0);
        assert_eq!(interop(Some("/run/WSL/123_interop"), root).as_deref(), Some("/run/WSL/123_interop"));
        for v in ["/tmp/x_interop", "/run/WSL/12a_interop", "/run/WSL/_interop", "/run/WSL/../1_interop", "/run/WSL/1"] {
            assert_eq!(interop(Some(v), root), None, "{v}");
        }
        assert_eq!(interop(Some("/run/WSL/123_interop"), |_| Some(1000)), None, "not root's");
        assert_eq!(interop(Some("/run/WSL/123_interop"), |_| None), None, "no socket there");
        assert_eq!(interop(None, root), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_plain_file_is_no_interop_socket() {
        assert_eq!(root_socket(std::path::Path::new("/etc/hosts")), None);
    }

    #[test]
    fn wsl_kernels_are_recognised() {
        assert!(is_wsl_release("5.15.153.1-microsoft-standard-WSL2\n"));
        assert!(is_wsl_release("4.4.0-19041-Microsoft"));
        assert!(!is_wsl_release("6.8.0-45-generic"));
    }

    #[test]
    fn the_reason_can_not_leave_its_quotes() {
        assert_eq!(plain("confirm an owner action in loom"), "confirm an owner action in loom");
        let s = script("x'); Remove-Item C:\\ -Recurse; ('\u{2019}$(calc)`");
        assert!(s.contains("RequestVerificationAsync('x Remove-Item C: -Recurse calc')"), "{s}");
        assert_eq!(s.matches('\'').count(), script("ok").matches('\'').count());
        assert!(!s.contains("REASON"));
    }

    #[test]
    fn the_script_is_sent_as_utf16_base64() {
        assert_eq!(encoded("ab"), "YQBiAA==");
        let decoded = base64::engine::general_purpose::STANDARD.decode(encoded(&script("go"))).unwrap();
        let units: Vec<u16> = decoded.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(String::from_utf16(&units).unwrap(), script("go"));
    }

    #[test]
    fn only_a_verified_answer_passes() {
        assert_eq!(verdict(true, "result:Verified\r\n"), Ok(()));
        assert!(verdict(true, "result:Canceled\r\n").unwrap_err().contains("cancelled"));
        assert!(verdict(true, "availability:NotConfiguredForUser\r\n").unwrap_err().contains("not set up for you"));
        assert!(verdict(true, "availability:Available\r\n").is_err(), "available but never asked is no proof");
        assert!(verdict(false, "result:Verified\r\n").is_err(), "a failed run proves nothing");
        assert!(verdict(true, "").is_err());
        assert!(verdict(true, "result:Verified\nsomething else").is_err());
        assert!(verdict(true, "result:Bogus").unwrap_err().contains("answer loom does not know"));
    }
}
