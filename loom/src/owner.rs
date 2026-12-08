//! Owner proof (D-648): an owner act from the terminal is proven by the person, never inferred from the
//! environment. The process asks the system once, and only when it has a terminal: an agent's shell has none, so it
//! is refused without a dialog, and a dialog the owner did not expect is theirs to decline. The board proves the owner
//! by its signed-in cookie instead.
//!
//! macOS asks for Touch ID or the Mac password (LocalAuthentication, below). Windows asks Windows Hello, Linux asks
//! polkit for the user's password, and Linux under WSL asks Windows Hello (CER-651, the `owner-proof` crate); any
//! other system refuses with the board.
//!
//! A database born with `LOOM_OWNER_PROOF=off` in the environment (the test suites set it in `.cargo/config.toml`)
//! records that at birth and never asks; the mode can't be changed afterwards, so an existing database always asks.

use std::sync::OnceLock;

use crate::error::{Error, Result};

/// Read only when a database is created.
pub const BIRTH_VAR: &str = "LOOM_OWNER_PROOF";
/// The meta row a database born without owner proof carries.
pub const META_KEY: &str = "owner.proof";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Required,
    Off,
}

static MODE: OnceLock<Mode> = OnceLock::new();
static PROVED: OnceLock<std::result::Result<(), String>> = OnceLock::new();
/// Set by a fresh proof (`prove_fresh`): this process's one act is the owner's.
static FRESH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static TERMINAL: OnceLock<bool> = OnceLock::new();

/// Set once per process from the database (`cli::app::App::open`); a library caller that never sets it, such as a
/// test, asks for nothing.
pub fn set_mode(m: Mode) {
    let _ = MODE.set(m);
}

pub fn mode() -> Mode {
    MODE.get().copied().unwrap_or(Mode::Off)
}

/// This process takes itself as having no terminal, whatever it has: an owner act from it is refused, never
/// asked. Only ever stricter (tests of the refusal; a daemon that must never show a dialog).
pub fn without_terminal() {
    let _ = TERMINAL.set(false);
}

/// The process has a controlling terminal: someone at a keyboard could have typed this.
pub fn at_terminal() -> bool {
    *TERMINAL.get_or_init(owner_proof::at_terminal)
}

/// Ok once the person has proven they are the owner in this process; refused otherwise.
pub fn prove() -> Result<()> {
    if mode() == Mode::Off || FRESH.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok(());
    }
    PROVED.get_or_init(ask).clone().map_err(Error::refused)
}

/// CER-745 (D-1392): one owner proof for the one act an agent's command asks for, the system's dialog showing
/// `reason`, loom's own words for that act. Asked with or without a terminal (the dialog needs the person, and a
/// program can't answer it), and never kept for another act: the command does that one act and ends.
pub fn prove_fresh(reason: &str) -> Result<()> {
    // A database that never asks has no proof to give, so an agent's act is never confirmed there.
    if mode() == Mode::Off {
        return Err(Error::refused(
            "this database never asks for owner proof, so nothing can confirm an agent's command: the owner does it \
             on the board or in their own terminal",
        ));
    }
    confirm(reason)
}

/// CER-745 review S6: an owner act from a terminal (a gate, an owner config key) asks with loom's words for that act,
/// as an agent's command does, so a command another program typed into a terminal shows what it would do.
pub fn prove_act(reason: &str) -> Result<()> {
    if mode() == Mode::Off || FRESH.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok(());
    }
    if !at_terminal() {
        return Err(Error::refused(no_terminal(platform::check())));
    }
    confirm(reason)
}

/// The system's check showing `reason` as given; refused where it can't show it (CER-745 review M2, S3).
fn confirm(reason: &str) -> Result<()> {
    confirm_action(reason)?;
    FRESH.store(true, std::sync::atomic::Ordering::SeqCst);
    Ok(())
}

/// CER-775: the desktop app's main window, which owns the system check's dialog (Windows Hello) in a process with no
/// console. 0 clears it. Elsewhere the dialog needs no owner window, so the value is kept and unused.
pub fn set_owner_window(window: isize) {
    owner_proof::set_owner_window(window);
}

/// The window set with `set_owner_window`, if any.
pub fn owner_window() -> Option<isize> {
    owner_proof::owner_window()
}

/// Ask for one desktop action without setting the CLI's cached proof.
pub fn confirm_action(reason: &str) -> Result<()> {
    if !platform::shows_reason(reason) {
        return Err(Error::refused(format!(
            "{} here can't show loom's words for this act (\"{reason}\"; {}), so it can't confirm it: the owner does \
             it on the board",
            platform::check(),
            platform::unshown_why()
        )));
    }
    platform::authenticate(reason)
        .map_err(|e| Error::refused(format!("{e}. The owner can also do it on the board, or in their own terminal")))
}

fn ask() -> std::result::Result<(), String> {
    if !at_terminal() {
        return Err(no_terminal(platform::check()));
    }
    platform::authenticate("confirm an owner action in loom")
}

/// Said before any dialog when the process has no terminal, naming this system's check.
fn no_terminal(check: &str) -> String {
    format!(
        "that is an owner act: loom asks the owner for {check} in their own terminal, and this process has no \
         terminal. The owner does it in a terminal or on the board."
    )
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::{CString, c_char, c_void};
    use std::sync::mpsc;
    use std::time::Duration;

    type Id = *mut c_void;
    type Sel = *mut c_void;

    /// LAPolicyDeviceOwnerAuthentication: Touch ID, a paired watch, or the account password.
    const POLICY: isize = 2;

    #[link(name = "LocalAuthentication", kind = "framework")]
    unsafe extern "C" {}
    #[link(name = "Foundation", kind = "framework")]
    unsafe extern "C" {}
    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> Id;
        fn sel_registerName(name: *const c_char) -> Sel;
        fn objc_msgSend();
    }
    unsafe extern "C" {
        static _NSConcreteStackBlock: [*const c_void; 32];
    }

    #[repr(C)]
    struct Descriptor {
        reserved: usize,
        size: usize,
    }

    /// The block ABI's layout for `^(BOOL success, NSError *error)`, capturing the channel to answer on.
    #[repr(C)]
    struct Block {
        isa: *const c_void,
        flags: i32,
        reserved: i32,
        invoke: unsafe extern "C" fn(*const Block, bool, Id),
        descriptor: *const Descriptor,
        answer: *const mpsc::Sender<bool>,
    }

    static DESCRIPTOR: Descriptor = Descriptor { reserved: 0, size: std::mem::size_of::<Block>() };

    unsafe extern "C" fn reply(block: *const Block, ok: bool, _error: Id) {
        // SAFETY: `answer` points at a leaked Sender, valid for the life of the process.
        let _ = unsafe { &*(*block).answer }.send(ok);
    }

    pub fn check() -> &'static str {
        "Touch ID or the Mac password"
    }

    /// LocalAuthentication shows the reason as given.
    pub fn shows_reason(_reason: &str) -> bool {
        true
    }

    pub fn unshown_why() -> &'static str {
        ""
    }

    fn sel(name: &str) -> Sel {
        let c = CString::new(name).expect("selector");
        unsafe { sel_registerName(c.as_ptr()) }
    }

    fn class(name: &str) -> Id {
        let c = CString::new(name).expect("class");
        unsafe { objc_getClass(c.as_ptr()) }
    }

    pub fn authenticate(reason: &str) -> Result<(), String> {
        let refused = |why: &str| Err(format!("the owner was not confirmed ({why}); nothing was done"));
        let la = class("LAContext");
        if la.is_null() {
            return refused("LocalAuthentication is not available");
        }
        // SAFETY: each objc_msgSend is called through the exact signature of the method it sends (arm64 needs it).
        unsafe {
            let msg = objc_msgSend as unsafe extern "C" fn();
            let send0: unsafe extern "C" fn(Id, Sel) -> Id = std::mem::transmute(msg);
            let can: unsafe extern "C" fn(Id, Sel, isize, *mut Id) -> bool = std::mem::transmute(msg);
            let string: unsafe extern "C" fn(Id, Sel, *const c_char) -> Id = std::mem::transmute(msg);
            let evaluate: unsafe extern "C" fn(Id, Sel, isize, Id, *const Block) = std::mem::transmute(msg);
            let ctx = send0(send0(la, sel("alloc")), sel("init"));
            if ctx.is_null() {
                return refused("LocalAuthentication did not start");
            }
            let mut error: Id = std::ptr::null_mut();
            if !can(ctx, sel("canEvaluatePolicy:error:"), POLICY, &mut error) {
                send0(ctx, sel("release"));
                return refused("this session can't show Touch ID or the password prompt");
            }
            let text = CString::new(reason).unwrap_or_default();
            let ns = string(class("NSString"), sel("stringWithUTF8String:"), text.as_ptr());
            let (tx, rx) = mpsc::channel();
            let answer: &'static mpsc::Sender<bool> = Box::leak(Box::new(tx));
            let block = Block {
                isa: (&raw const _NSConcreteStackBlock).cast(),
                flags: 0,
                reserved: 0,
                invoke: reply,
                descriptor: &DESCRIPTOR,
                answer,
            };
            evaluate(ctx, sel("evaluatePolicy:localizedReason:reply:"), POLICY, ns, &block);
            let ok = rx.recv_timeout(Duration::from_secs(120)).unwrap_or(false);
            send0(ctx, sel("release"));
            if ok { Ok(()) } else { refused("Touch ID or the password was declined or timed out") }
        }
    }
}

/// Windows Hello on Windows and under WSL, polkit on Linux, the board anywhere else (CER-651).
#[cfg(not(target_os = "macos"))]
mod platform {
    pub fn check() -> &'static str {
        owner_proof::check_name()
    }

    pub fn shows_reason(reason: &str) -> bool {
        owner_proof::shows_reason(reason)
    }

    pub fn unshown_why() -> &'static str {
        owner_proof::unshown_why()
    }

    pub fn authenticate(reason: &str) -> Result<(), String> {
        owner_proof::authenticate(reason)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_terminal_names_this_systems_check_and_the_board() {
        let said = no_terminal(platform::check());
        assert!(said.contains(platform::check()) && said.contains("on the board"), "{said}");
        #[cfg(target_os = "macos")]
        assert_eq!(
            said,
            "that is an owner act: loom asks the owner for Touch ID or the Mac password in their own terminal, and \
             this process has no terminal. The owner does it in a terminal or on the board."
        );
    }
}
