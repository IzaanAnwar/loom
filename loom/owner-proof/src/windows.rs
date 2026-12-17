//! Windows: Windows Hello (fingerprint, face or PIN) through the WinRT `UserConsentVerifier`. The dialog is tied to the
//! desktop app's window when the app named one (CER-775), else to the console window when there is one, so it opens in
//! front of where the owner asked.

use windows::Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Console::{CONSOLE_MODE, GetConsoleMode, GetConsoleWindow, GetStdHandle, STD_INPUT_HANDLE};
use windows::Win32::System::WinRT::IUserConsentVerifierInterop;
use windows::core::{HSTRING, factory};
use windows_future::IAsyncOperation;

use crate::{hello, refused};

pub fn authenticate(reason: &str) -> Result<(), String> {
    available()?;
    let message = HSTRING::from(reason);
    let asked = for_app(&message)
        .or_else(|_| for_console(&message))
        .or_else(|_| UserConsentVerifier::RequestVerificationAsync(&message))
        .and_then(|op| op.join())
        .map_err(|_| refused("Windows Hello could not be asked"))?;
    hello::verification(asked.0)
}

/// Windows Hello can be shown here; asks nothing of the person.
fn available() -> Result<(), String> {
    let available = UserConsentVerifier::CheckAvailabilityAsync()
        .and_then(|op| op.join())
        .map_err(|_| refused("Windows Hello could not be started"))?;
    hello::availability(available.0)
}

/// Stdin is a console input buffer: a pipe or a file has no console mode.
pub fn stdin_is_console() -> bool {
    let mut mode = CONSOLE_MODE::default();
    // SAFETY: GetStdHandle takes a constant; GetConsoleMode writes one CONSOLE_MODE to a local that outlives the call.
    unsafe { GetStdHandle(STD_INPUT_HANDLE).is_ok_and(|stdin| GetConsoleMode(stdin, &mut mode).is_ok()) }
}

/// The process's console has a window (a pseudo console's counts): one made without a window has none.
pub fn console_has_window() -> bool {
    // SAFETY: GetConsoleWindow takes nothing and returns a handle or null.
    !unsafe { GetConsoleWindow() }.is_invalid()
}

/// The request owned by the desktop app's window (`crate::set_owner_window`).
fn for_app(message: &HSTRING) -> windows::core::Result<IAsyncOperation<UserConsentVerificationResult>> {
    let window = HWND(crate::owner_window().ok_or_else(windows::core::Error::empty)? as *mut core::ffi::c_void);
    for_window(window, message)
}

/// The request owned by the console window, so Windows puts the dialog in front of it.
fn for_console(message: &HSTRING) -> windows::core::Result<IAsyncOperation<UserConsentVerificationResult>> {
    // SAFETY: GetConsoleWindow takes nothing and returns a handle or null.
    let window = unsafe { GetConsoleWindow() };
    if window.is_invalid() {
        return Err(windows::core::Error::empty());
    }
    for_window(window, message)
}

fn for_window(window: HWND, message: &HSTRING) -> windows::core::Result<IAsyncOperation<UserConsentVerificationResult>> {
    let interop = factory::<UserConsentVerifier, IUserConsentVerifierInterop>()?;
    // SAFETY: `window` is a live top-level window of this process (the console or the app's main window), and
    // `message` outlives the call.
    unsafe { interop.RequestVerificationForWindowAsync(window, message) }
}

#[cfg(test)]
mod tests {
    /// On a real Windows machine (CI runs it with `--ignored`): the WinRT check starts and answers in words loom knows.
    /// It only asks whether Windows Hello is available, so no dialog can appear.
    #[test]
    #[ignore = "calls WinRT on a real Windows machine"]
    fn windows_hello_availability_answers() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(super::available()));
        let answer =
            rx.recv_timeout(std::time::Duration::from_secs(60)).expect("Windows Hello answered within a minute");
        eprintln!("Windows Hello availability: {answer:?}");
        if let Err(why) = answer {
            assert!(why.contains("on the board") && !why.contains("could not be started"), "{why}");
        }
    }
}
