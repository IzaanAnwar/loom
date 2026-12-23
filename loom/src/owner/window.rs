//! The owner's unlock window: one proof lets ordinary owner acts through on this Mac, in any process, until
//! `owner.unlock_for` ends, `loom owner lock` runs or the Mac restarts.
//!
//! It is a Keychain item (service "loom", account `<database>#owner-unlock`) written only after the system check
//! says yes, and read with Keychain prompts off. A record from another boot, or ending later than
//! `owner.unlock_for` from now, is ignored.
//!
//! The window is a convenience and a tripwire, not a security boundary against code running as the same user: any
//! Keychain client can plant a record, and the pre-bash hook only blocks the `security` CLI. Critical acts never
//! read it, so they are the boundary. Other systems have no window.

use std::sync::Mutex;
use std::time::Duration;

pub const ITEM: &str = "owner-unlock";

struct Cfg {
    account: String,
    unlock_for_ms: i64,
}

static CFG: Mutex<Option<Cfg>> = Mutex::new(None);

/// Set once the database is known (`App::open`): its item's account and `owner.unlock_for`.
pub fn configure(account: String, unlock_for: Duration) {
    let unlock_for = unlock_for.min(MAX);
    *CFG.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(Cfg { account, unlock_for_ms: i64::try_from(unlock_for.as_millis()).unwrap_or(i64::MAX) });
}

/// The longest window, whatever the setting says.
const MAX: Duration = Duration::from_secs(24 * 3600);

/// How long one proof unlocks ordinary acts for: 0 when there is no window here.
pub fn unlock_for_ms() -> i64 {
    let cfg = CFG.lock().unwrap_or_else(|e| e.into_inner());
    match (&*cfg, keep::usable()) {
        (Some(c), true) => c.unlock_for_ms.max(0),
        _ => 0,
    }
}

fn account() -> Option<String> {
    CFG.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|c| c.account.clone())
}

/// When the window ends, if it is open at `now_ms`.
pub fn open_until(now_ms: i64) -> Option<i64> {
    let span = unlock_for_ms();
    if span == 0 {
        return None;
    }
    let record = keep::read(&account()?)?;
    let until = parse(&record, keep::boot()?)?;
    (until > now_ms && until <= now_ms.saturating_add(span)).then_some(until)
}

/// Opens (or moves out) the window after a proof the system confirmed at `now_ms`: its end.
pub fn open(now_ms: i64) -> Option<i64> {
    let span = unlock_for_ms();
    if span == 0 {
        return None;
    }
    let (account, boot) = (account()?, keep::boot()?);
    let until = now_ms.saturating_add(span);
    keep::write(&account, &format!("v1;until={until};boot={boot}")).then_some(until)
}

/// Ends the window: whether one was kept.
pub fn close() -> bool {
    account().is_some_and(|a| keep::delete(&a))
}

/// How far macOS may move `kern.boottime` within one boot (a clock correction after sleep), in seconds.
const BOOT_DRIFT: u64 = 60;

/// `v1;until=<unix ms>;boot=<boot id>`, taken only for this boot.
fn parse(record: &str, boot: i64) -> Option<i64> {
    let mut parts = record.trim().split(';');
    if parts.next()? != "v1" {
        return None;
    }
    let until = parts.next()?.strip_prefix("until=")?.parse::<i64>().ok()?;
    let made_in = parts.next()?.strip_prefix("boot=")?.parse::<i64>().ok()?;
    (made_in.abs_diff(boot) <= BOOT_DRIFT && parts.next().is_none()).then_some(until)
}

/// The test suites' Keychain: memory, and a boot they set.
#[cfg(any(test, feature = "test-fault"))]
pub mod fake {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    pub static ITEMS: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());
    pub static BOOT: Mutex<Option<i64>> = Mutex::new(None);
    pub static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    pub fn on() -> bool {
        ON.load(std::sync::atomic::Ordering::SeqCst)
    }
}

mod keep {
    #[cfg(any(test, feature = "test-fault"))]
    use super::fake;

    pub fn usable() -> bool {
        #[cfg(any(test, feature = "test-fault"))]
        if fake::on() {
            return true;
        }
        cfg!(target_os = "macos") && !cfg!(test)
    }

    pub fn boot() -> Option<i64> {
        #[cfg(any(test, feature = "test-fault"))]
        if fake::on() {
            return Some(fake::BOOT.lock().unwrap_or_else(|e| e.into_inner()).unwrap_or(1));
        }
        system::boot()
    }

    pub fn read(account: &str) -> Option<String> {
        #[cfg(any(test, feature = "test-fault"))]
        if fake::on() {
            return fake::ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get(account).cloned();
        }
        system::read(account)
    }

    pub fn write(account: &str, value: &str) -> bool {
        #[cfg(any(test, feature = "test-fault"))]
        if fake::on() {
            fake::ITEMS.lock().unwrap_or_else(|e| e.into_inner()).insert(account.into(), value.into());
            return true;
        }
        system::write(account, value)
    }

    pub fn delete(account: &str) -> bool {
        #[cfg(any(test, feature = "test-fault"))]
        if fake::on() {
            return fake::ITEMS.lock().unwrap_or_else(|e| e.into_inner()).remove(account).is_some();
        }
        system::delete(account)
    }

    #[cfg(all(target_os = "macos", not(test)))]
    mod system {
        use security_framework::os::macos::keychain::SecKeychain;
        use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

        use crate::system_store::SERVICE;

        /// The kernel's boot time in seconds: a record from an earlier boot never holds.
        pub fn boot() -> Option<i64> {
            let mut tv = libc::timeval { tv_sec: 0, tv_usec: 0 };
            let mut size = std::mem::size_of::<libc::timeval>();
            let name = c"kern.boottime";
            // SAFETY: `tv` is a timeval of `size` bytes, which is what kern.boottime returns.
            let r =
                unsafe { libc::sysctlbyname(name.as_ptr(), (&raw mut tv).cast(), &mut size, std::ptr::null_mut(), 0) };
            (r == 0 && tv.tv_sec > 0).then_some(tv.tv_sec)
        }

        /// Read with the Keychain's prompts off: an item a former build of loom made (another signature) reads as
        /// none, so no dialog ever comes from the window; the next proof replaces it.
        pub fn read(account: &str) -> Option<String> {
            let _quiet = SecKeychain::disable_user_interaction().ok()?;
            get_generic_password(SERVICE, account).ok().and_then(|b| String::from_utf8(b).ok())
        }

        /// A new item made by this binary: the old one (perhaps a former build's, which this one can't change
        /// without a prompt) is deleted first. Two proofs at once can race here; the loser only asks again later.
        pub fn write(account: &str, value: &str) -> bool {
            let _quiet = SecKeychain::disable_user_interaction().ok();
            let _ = delete_generic_password(SERVICE, account);
            set_generic_password(SERVICE, account, value.as_bytes()).is_ok()
        }

        pub fn delete(account: &str) -> bool {
            let _quiet = SecKeychain::disable_user_interaction().ok();
            delete_generic_password(SERVICE, account).is_ok()
        }
    }

    /// No Keychain prompt here, so no window: each process asks once, as before.
    #[cfg(any(not(target_os = "macos"), test))]
    mod system {
        pub fn boot() -> Option<i64> {
            None
        }
        pub fn read(_account: &str) -> Option<String> {
            None
        }
        pub fn write(_account: &str, _value: &str) -> bool {
            false
        }
        pub fn delete(_account: &str) -> bool {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_holds_only_in_its_own_boot() {
        assert_eq!(parse("v1;until=5000;boot=7", 7), Some(5000));
        assert_eq!(parse("v1;until=5000;boot=7", 37), Some(5000), "a clock correction moves the boot time a little");
        assert_eq!(parse("v1;until=5000;boot=7", 700), None, "made before a restart");
        assert_eq!(parse(&format!("v1;until=5000;boot={}", i64::MIN), 7), None, "a planted extreme boot");
        assert_eq!(parse("v1;until=5000", 7), None);
        assert_eq!(parse("v2;until=5000;boot=7", 7), None);
        assert_eq!(parse("v1;until=5000;boot=7;x", 7), None);
    }
}
