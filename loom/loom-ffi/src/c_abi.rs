// Adapted from OpenBoard's C bridge (MIT). See THIRD_PARTY_NOTICES.md.

use std::ffi::{CStr, CString, c_char};
use std::ptr;

use loom::error::{Error, Result};

use super::{DesktopCore, guarded, json_answer};

fn owned(value: String) -> *mut c_char {
    CString::new(value).expect("JSON escapes embedded NULs").into_raw()
}

unsafe fn text<'a>(value: *const c_char) -> Result<&'a str> {
    if value.is_null() {
        return Err(Error::usage("expected a string"));
    }
    // The caller supplies a NUL-terminated string valid for the call.
    unsafe { CStr::from_ptr(value) }.to_str().map_err(|_| Error::usage("expected UTF-8"))
}

/// # Safety
/// options is a NUL-terminated string. error is null or writable storage for a pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn loom_desktop_open(options: *const c_char, error: *mut *mut c_char) -> *mut DesktopCore {
    if !error.is_null() {
        unsafe { *error = ptr::null_mut() };
    }
    match guarded(|| DesktopCore::start(unsafe { text(options)? })) {
        Ok(core) => Box::into_raw(Box::new(core)),
        Err(failure) => {
            if !error.is_null() {
                unsafe { *error = owned(json_answer(Err(failure))) };
            }
            ptr::null_mut()
        }
    }
}

/// # Safety
/// core is null or a live handle from loom_desktop_open. name and args are NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn loom_desktop_call(
    core: *const DesktopCore,
    name: *const c_char,
    args: *const c_char,
) -> *mut c_char {
    owned(json_answer(guarded(|| {
        let core = unsafe { core.as_ref() }.ok_or_else(|| Error::usage("the desktop core is not open"))?;
        unsafe { core.send(text(name)?.into(), text(args)?.into()) }
    })))
}

/// # Safety
/// core is null or a live handle from loom_desktop_open.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn loom_desktop_changes_poll(core: *const DesktopCore, after_seq: i64, limit: u32) -> *mut c_char {
    let args = CString::new(serde_json::json!({ "after_seq": after_seq, "limit": limit }).to_string()).unwrap();
    unsafe { loom_desktop_call(core, c"changes.poll".as_ptr(), args.as_ptr()) }
}

/// # Safety
/// core is null or an open handle with no concurrent calls. Close each handle once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn loom_desktop_close(core: *mut DesktopCore) {
    if !core.is_null() {
        let _ = guarded(|| {
            drop(unsafe { Box::from_raw(core) });
            Ok(())
        });
    }
}

/// # Safety
/// value is null or a returned string that has yet to be freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn loom_desktop_string_free(value: *mut c_char) {
    if !value.is_null() {
        drop(unsafe { CString::from_raw(value) });
    }
}
