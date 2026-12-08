//! CER-775: what a C ABI client (the Windows app) needs at launch that only the uniffi surface had: the paths from its
//! `--config` and `--db` arguments, and the window that owns the system check's dialog (Windows Hello). Kept apart
//! from `c_abi.rs` so the Mac and Windows builders never edit the same file.

use std::ffi::{CStr, CString, c_char};

use loom::error::{Error, Result};

use super::{guarded, json_answer, runtime};

/// A path argument: null or empty means "not given".
unsafe fn optional(value: *const c_char) -> Result<Option<String>> {
    if value.is_null() {
        return Ok(None);
    }
    // The caller supplies a NUL-terminated string valid for the call.
    let text = unsafe { CStr::from_ptr(value) }.to_str().map_err(|_| Error::usage("expected UTF-8"))?;
    Ok(Some(text.to_owned()))
}

/// The options `loom_desktop_open` takes, as `{"ok": options}`, or `{"error": ...}`: the app's `--config` and `--db`
/// files when given (the live setup is never read then), else the user's loom setup. Free the answer with
/// `loom_desktop_string_free`.
///
/// # Safety
/// config and database are null or NUL-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn loom_desktop_paths(config: *const c_char, database: *const c_char) -> *mut c_char {
    let answer = guarded(|| {
        let config = unsafe { optional(config)? };
        let database = unsafe { optional(database)? };
        runtime::Paths::launch(config, database).and_then(runtime::value)
    });
    CString::new(json_answer(answer)).expect("JSON escapes embedded NULs").into_raw()
}

/// The app's main window (an HWND on Windows), which owns the Windows Hello dialog loom shows with its own words for a
/// gate or an owner setting. 0 clears it.
#[unsafe(no_mangle)]
pub extern "C" fn loom_desktop_owner_window(window: isize) {
    loom::owner::set_owner_window(window);
}

#[cfg(test)]
mod tests {
    use std::ffi::{CStr, CString};

    use serde_json::Value;

    use super::*;

    fn answer(config: Option<&str>, database: Option<&str>) -> Value {
        let config = config.map(|text| CString::new(text).unwrap());
        let database = database.map(|text| CString::new(text).unwrap());
        let raw = unsafe {
            loom_desktop_paths(
                config.as_ref().map_or(std::ptr::null(), |text| text.as_ptr()),
                database.as_ref().map_or(std::ptr::null(), |text| text.as_ptr()),
            )
        };
        let text = unsafe { CStr::from_ptr(raw) }.to_str().unwrap().to_owned();
        unsafe { super::super::c_abi::loom_desktop_string_free(raw) };
        serde_json::from_str(&text).unwrap()
    }

    /// The C ABI answers as the uniffi `desktop_paths` does: `--db` pins the database, `--config` alone is refused.
    #[test]
    fn launch_paths_over_the_c_abi_pin_the_database() {
        let dir = std::env::temp_dir().join(format!("loom-ffi-c-launch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("loom.toml");
        std::fs::write(&config, "").unwrap();
        let database = dir.join("loom.db");
        let (config, database) = (config.display().to_string(), database.display().to_string());

        let pinned = answer(Some(&config), Some(&database));
        assert_eq!(pinned["ok"]["database"], Value::String(database.clone()), "{pinned}");
        assert_eq!(pinned["ok"]["config"], Value::String(config.clone()), "{pinned}");
        assert_eq!(pinned["ok"]["pinned"], Value::Bool(true), "{pinned}");

        let refused = answer(Some(&config), None);
        assert!(refused["error"]["message"].as_str().unwrap().contains("--db"), "{refused}");
        let empty = answer(Some(&config), Some(""));
        assert!(empty["error"]["message"].as_str().unwrap().contains("--db"), "an empty --db is not given: {empty}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_owner_window_reaches_the_owner_proof() {
        loom_desktop_owner_window(0x2a);
        assert_eq!(loom::owner::owner_window(), Some(0x2a));
        loom_desktop_owner_window(0);
        assert_eq!(loom::owner::owner_window(), None);
    }
}
