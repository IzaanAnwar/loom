//! Owner proof. An owner act from the terminal is proven by the person, never inferred from the
//! environment: a process with no terminal is refused without a dialog, and a dialog the owner did not expect is
//! theirs to decline. The board proves the owner by its signed-in cookie instead.
//!
//! How often: every proof names its act (`Act`, the one list in `act`). A critical act asks every time, with loom's
//! words for it; critical acts are the boundary. An ordinary act asks only when the owner's unlock window is closed
//! (`window`, a convenience, not a boundary): one yes opens it for `owner.unlock_for` for every process on this Mac.
//! An agent's relayed act that passes on the window is recorded as the agent's, under the window. The board takes
//! ordinary acts with no dialog. Each dialog is logged (`take_proofs`) and recorded as an `owner.proof` event.
//!
//! macOS asks for Touch ID or the Mac password (LocalAuthentication, below). Windows asks Windows Hello, Linux asks
//! polkit for the user's password, and Linux under WSL asks Windows Hello (the `owner-proof` crate); any
//! other system refuses with the board.
//!
//! A database born with `LOOM_OWNER_PROOF=off` in the environment (the test suites set it in `.cargo/config.toml`)
//! records that at birth and never asks; the mode can't be changed afterwards, so an existing database always asks.

pub mod act;
pub mod window;

use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;

pub use act::Act;

use crate::error::{Error, Result};

/// Read only when a database is created.
pub const BIRTH_VAR: &str = "LOOM_OWNER_PROOF";
/// The meta row a database born without owner proof carries.
pub const META_KEY: &str = "owner.proof";
/// The setting for how long one proof unlocks ordinary acts.
pub const UNLOCK_FOR: &str = "owner.unlock_for";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Required,
    Off,
}

static MODE: OnceLock<Mode> = OnceLock::new();
/// This process's answer to the plain ordinary proof (`prove`), asked once.
static PROVED: Mutex<Option<std::result::Result<(), String>>> = Mutex::new(None);
/// Set by a confirmed dialog: this process's one act is the owner's.
static FRESH: AtomicBool = AtomicBool::new(false);
/// Critical acts this process confirmed, by their words: one act checked twice in one command asks once.
static CONFIRMED: Mutex<Vec<(Act, String)>> = Mutex::new(Vec::new());
static TERMINAL: OnceLock<bool> = OnceLock::new();
/// What this process asked the owner, for `owner.proof` events.
static PROOFS: Mutex<Vec<Proof>> = Mutex::new(Vec::new());
/// An ordinary act this process took on the open window, logged once.
static WINDOW_USED: AtomicBool = AtomicBool::new(false);

/// One owner proof this process took: a dialog shown (`asked`), or an ordinary act let through by the open window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Proof {
    pub act: Act,
    pub critical: bool,
    pub words: String,
    pub asked: bool,
    pub confirmed: bool,
    /// When the window it opened, or let this act through on, ends (unix ms).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unlocked_until: Option<i64>,
}

/// Set once per process from the database (`cli::app::App::open`); a library caller that never sets it, such as a
/// test, asks for nothing.
pub fn set_mode(m: Mode) {
    let _ = MODE.set(m);
}

pub fn mode() -> Mode {
    MODE.get().copied().unwrap_or(Mode::Off)
}

/// Whether this database asks for the owner's proof: one born without it (`BIRTH_VAR`) never does, so no act on
/// it needs a dialog and no app marks one.
pub fn proof_on(r: &dyn crate::store::Reader) -> Result<bool> {
    Ok(r.meta(META_KEY)?.as_deref() != Some("off"))
}

/// This process takes itself as having no terminal, whatever it has: an owner act from it is refused, never
/// asked. Only ever stricter (tests of the refusal; a daemon that must never show a dialog).
pub fn without_terminal() {
    let _ = TERMINAL.set(false);
}

/// The process has a controlling terminal: someone at a keyboard could have typed this.
pub fn at_terminal() -> bool {
    #[cfg(any(test, feature = "test-fault"))]
    if let Some(t) = testing::terminal() {
        return t;
    }
    *TERMINAL.get_or_init(owner_proof::at_terminal)
}

/// The proofs this process took since the last call, to record.
pub fn take_proofs() -> Vec<Proof> {
    std::mem::take(&mut *PROOFS.lock().unwrap_or_else(|e| e.into_inner()))
}

fn log(p: Proof) {
    PROOFS.lock().unwrap_or_else(|e| e.into_inner()).push(p);
}

fn now_ms() -> i64 {
    #[cfg(any(test, feature = "test-fault"))]
    if let Some(ms) = testing::now() {
        return ms;
    }
    crate::clock::Clock::now(&crate::clock::SystemClock).unix_ms()
}

/// The window's span in words for a dialog: "8h".
fn span_words(ms: i64) -> String {
    let secs = ms / 1000;
    match secs {
        s if s % 86_400 == 0 => format!("{}d", s / 86_400),
        s if s % 3600 == 0 => format!("{}h", s / 3600),
        s if s % 60 == 0 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

/// An ordinary act goes through on the open window, without a dialog.
fn on_window(act: Act, words: &str) -> bool {
    if act.critical() {
        return false;
    }
    let Some(until) = window::open_until(now_ms()) else { return false };
    if !WINDOW_USED.swap(true, Ordering::SeqCst) {
        log(Proof {
            act,
            critical: false,
            words: words.into(),
            asked: false,
            confirmed: true,
            unlocked_until: Some(until),
        });
    }
    true
}

/// The dialog for `act`: loom's words, and for an ordinary act what else the yes unlocks.
fn ask_for(act: Act, words: &str) -> Result<()> {
    let span = window::unlock_for_ms();
    let shown = match act.critical() || span == 0 {
        true => words.to_string(),
        false => format!("{words} (and unlock everyday owner acts on this Mac for {})", span_words(span)),
    };
    let asked = authenticate(&shown);
    let unlocked_until = match (&asked, act.critical()) {
        (Ok(()), false) => window::open(now_ms()),
        _ => None,
    };
    log(Proof {
        act,
        critical: act.critical(),
        words: shown.clone(),
        asked: true,
        confirmed: asked.is_ok(),
        unlocked_until,
    });
    asked
}

/// The plain ordinary proof (`Ctx::prove_owner`): Ok once the person has proven they are the owner, on the open
/// window or in this process; refused otherwise.
pub fn prove() -> Result<()> {
    if mode() == Mode::Off || FRESH.load(Ordering::SeqCst) {
        return Ok(());
    }
    let mut proved = PROVED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = proved.as_ref() {
        return p.clone().map_err(Error::refused);
    }
    if !at_terminal() {
        let refused = no_terminal(platform::check());
        *proved = Some(Err(refused.clone()));
        return Err(Error::refused(refused));
    }
    let words = "confirm an owner action in loom";
    if on_window(Act::Ordinary, words) {
        *proved = Some(Ok(()));
        return Ok(());
    }
    let asked = ask_for(Act::Ordinary, words).map_err(|e| e.message);
    *proved = Some(asked.clone());
    asked.map_err(Error::refused)
}

/// How an agent's relayed act was let through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pass {
    /// The owner saw its words in a dialog and said yes.
    Shown,
    /// It went through on the owner's open unlock window: the agent's act, not the owner's confirmation.
    Window,
}

/// The owner's proof for an agent's command, the system's dialog showing `words`, loom's own words for that act.
/// Asked with or without a terminal (the dialog needs the person, and a program can't answer it). Never passes on
/// the unlock window.
pub fn prove_fresh(act: Act, words: &str) -> Result<()> {
    relayed_allowed()?;
    if confirmed_before(act, words) {
        return Ok(());
    }
    confirm(act, words)
}

/// As `prove_fresh`, except an ordinary act goes through on the open window (`Pass::Window`).
pub fn prove_relayed(act: Act, words: &str) -> Result<Pass> {
    relayed_allowed()?;
    if on_window(act, words) {
        return Ok(Pass::Window);
    }
    prove_fresh(act, words).map(|_| Pass::Shown)
}

/// An agent's relayed config change of `keys`: on the window only when every key may pass on it
/// (`act::passes_on_window`), else the owner's dialog.
pub fn prove_relayed_keys(keys: &[&str], words: &str) -> Result<Pass> {
    let act = Act::of_keys(keys.iter().copied());
    if keys.iter().all(|k| act::passes_on_window(k)) {
        return prove_relayed(act, words);
    }
    prove_fresh(act, words).map(|_| Pass::Shown)
}

/// A database that never asks has no proof to give, so an agent's act is never confirmed there.
fn relayed_allowed() -> Result<()> {
    if mode() == Mode::Off {
        return Err(Error::refused(
            "this database never asks for owner proof, so nothing can confirm an agent's command: the owner does it \
             on the board or in their own terminal",
        ));
    }
    Ok(())
}

/// An owner act from a terminal (a gate, an owner config key, a secret) asks with loom's words for that act, as an
/// agent's command does, so a command another program typed into a terminal shows what it would do. An ordinary act
/// goes through on the open window; a critical one always asks.
pub fn prove_act(act: Act, words: &str) -> Result<()> {
    if mode() == Mode::Off {
        return Ok(());
    }
    if !act.critical() && FRESH.load(Ordering::SeqCst) {
        return Ok(());
    }
    if !at_terminal() {
        return Err(Error::refused(no_terminal(platform::check())));
    }
    if on_window(act, words) || confirmed_before(act, words) {
        return Ok(());
    }
    confirm(act, words)
}

fn confirmed_before(act: Act, words: &str) -> bool {
    act.critical() && CONFIRMED.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(a, w)| *a == act && w == words)
}

/// The system's check showing `words`; refused where it can't show them.
fn confirm(act: Act, words: &str) -> Result<()> {
    if !platform::shows_reason(words) {
        return Err(unshown(words));
    }
    ask_for(act, words).map_err(|e| {
        Error::refused(format!("{}. The owner can also do it on the board, or in their own terminal", e.message))
    })?;
    FRESH.store(true, Ordering::SeqCst);
    if act.critical() {
        CONFIRMED.lock().unwrap_or_else(|e| e.into_inner()).push((act, words.to_string()));
    }
    Ok(())
}

fn unshown(words: &str) -> Error {
    Error::refused(format!(
        "{} here can't show loom's words for this act (\"{words}\"; {}), so it can't confirm it: the owner does it on \
         the board",
        platform::check(),
        platform::unshown_why()
    ))
}

/// The system's check itself, or the test suites' stand-in.
fn authenticate(words: &str) -> Result<()> {
    #[cfg(any(test, feature = "test-fault"))]
    if let Some(answer) = testing::answer(words) {
        return answer.map_err(Error::refused);
    }
    platform::authenticate(words).map_err(Error::refused)
}

/// The desktop app's main window, which owns the system check's dialog (Windows Hello) in a process with no
/// console. 0 clears it. Elsewhere the dialog needs no owner window, so the value is kept and unused.
pub fn set_owner_window(window: isize) {
    owner_proof::set_owner_window(window);
}

/// The window set with `set_owner_window`, if any.
pub fn owner_window() -> Option<isize> {
    owner_proof::owner_window()
}

/// The desktop app's owner act, signed in like the board: an ordinary act takes no dialog, a critical one asks with
/// loom's words every time. Never sets the CLI's cached proof.
pub fn confirm_action(act: Act, words: &str) -> Result<()> {
    if !act.critical() {
        return Ok(());
    }
    if !platform::shows_reason(words) {
        return Err(unshown(words));
    }
    ask_for(act, words).map_err(|e| {
        Error::refused(format!("{}. The owner can also do it on the board, or in their own terminal", e.message))
    })
}

/// Ends the unlock window on this Mac early (`loom owner lock`): whether one was open.
pub fn lock() -> bool {
    *PROVED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    window::close()
}

/// When the unlock window ends, if it is open now.
pub fn unlocked_until() -> Option<i64> {
    window::open_until(now_ms())
}

/// Said before any dialog when the process has no terminal, naming this system's check.
fn no_terminal(check: &str) -> String {
    format!(
        "that is an owner act: loom asks the owner for {check} in their own terminal, and this process has no \
         terminal. The owner does it in a terminal or on the board."
    )
}

/// The test suites' stand-ins for the system's check, the terminal, the clock and the Keychain, and a fresh
/// "process" (this process's cached proof forgotten; the window, like the Keychain, stays).
#[cfg(any(test, feature = "test-fault"))]
pub mod testing {
    use std::sync::Mutex;
    use std::sync::atomic::Ordering;

    type Check = fn(&str) -> bool;

    static CHECK: Mutex<Option<Check>> = Mutex::new(None);
    static TERMINAL: Mutex<Option<bool>> = Mutex::new(None);
    static NOW: Mutex<Option<i64>> = Mutex::new(None);

    /// The system's check answers `check(words)`; the window is kept in memory, in boot 1.
    pub fn fake(check: Check) {
        *CHECK.lock().unwrap_or_else(|e| e.into_inner()) = Some(check);
        super::window::fake::ON.store(true, Ordering::SeqCst);
    }

    pub fn set_terminal(at: bool) {
        *TERMINAL.lock().unwrap_or_else(|e| e.into_inner()) = Some(at);
    }

    pub fn set_now(ms: i64) {
        *NOW.lock().unwrap_or_else(|e| e.into_inner()) = Some(ms);
    }

    pub fn set_boot(boot: i64) {
        *super::window::fake::BOOT.lock().unwrap_or_else(|e| e.into_inner()) = Some(boot);
    }

    /// Plants a record in the fake Keychain, as a program other than loom could.
    pub fn plant(account: &str, record: &str) {
        super::window::fake::ITEMS.lock().unwrap_or_else(|e| e.into_inner()).insert(account.into(), record.into());
    }

    /// A new process: nothing proven or confirmed in it yet.
    pub fn new_process() {
        *super::PROVED.lock().unwrap_or_else(|e| e.into_inner()) = None;
        super::FRESH.store(false, Ordering::SeqCst);
        super::WINDOW_USED.store(false, Ordering::SeqCst);
        super::CONFIRMED.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    pub(super) fn answer(words: &str) -> Option<Result<(), String>> {
        let check = (*CHECK.lock().unwrap_or_else(|e| e.into_inner()))?;
        Some(if check(words) { Ok(()) } else { Err("the owner was not confirmed (declined); nothing was done".into()) })
    }

    pub(super) fn terminal() -> Option<bool> {
        *TERMINAL.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn now() -> Option<i64> {
        *NOW.lock().unwrap_or_else(|e| e.into_inner())
    }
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

/// Windows Hello on Windows and under WSL, polkit on Linux, the board anywhere else.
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
