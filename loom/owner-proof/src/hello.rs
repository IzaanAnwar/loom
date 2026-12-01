//! What Windows Hello answered, in plain words. The native check reads the WinRT enums' values; the WSL check reads
//! the names PowerShell prints. Both land here, so both refuse the same way.

use crate::refused;

/// `UserConsentVerifierAvailability` and `UserConsentVerificationResult` share their values, except that 0 is
/// `Available` in one and `Verified` in the other.
pub fn code_of(name: &str) -> Option<i32> {
    Some(match name.trim() {
        "Available" | "Verified" => 0,
        "DeviceNotPresent" => 1,
        "NotConfiguredForUser" => 2,
        "DisabledByPolicy" => 3,
        "DeviceBusy" => 4,
        "RetriesExhausted" => 5,
        "Canceled" => 6,
        _ => return None,
    })
}

fn why(code: i32) -> &'static str {
    match code {
        1 => "this computer has no fingerprint reader, camera or PIN for Windows Hello",
        2 => {
            "Windows Hello is not set up for you: add a PIN, fingerprint or face in Settings, Accounts, Sign-in options"
        }
        3 => "Windows Hello is turned off by a policy on this computer",
        4 => "Windows Hello is busy; try again",
        5 => "too many Windows Hello tries failed",
        6 => "Windows Hello was cancelled",
        _ => "Windows Hello gave an answer loom does not know",
    }
}

/// Before asking: Windows Hello can be shown here (`UserConsentVerifierAvailability`).
pub fn availability(code: i32) -> Result<(), String> {
    if code == 0 { Ok(()) } else { Err(refused(why(code))) }
}

/// After asking: the person passed Windows Hello (`UserConsentVerificationResult`).
pub fn verification(code: i32) -> Result<(), String> {
    if code == 0 { Ok(()) } else { Err(refused(why(code))) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_verified_passes() {
        assert_eq!(verification(0), Ok(()));
        for code in 1..=7 {
            let r = verification(code).unwrap_err();
            assert!(r.contains("nothing was done") && r.contains("on the board"), "{code}: {r}");
        }
        assert!(verification(-1).is_err());
    }

    #[test]
    fn unavailable_hello_refuses_before_any_dialog() {
        assert_eq!(availability(0), Ok(()));
        assert!(availability(code_of("NotConfiguredForUser").unwrap()).unwrap_err().contains("not set up for you"));
        assert!(availability(code_of("DeviceNotPresent").unwrap()).unwrap_err().contains("no fingerprint reader"));
        assert!(availability(code_of("DisabledByPolicy").unwrap()).unwrap_err().contains("turned off by a policy"));
        assert!(availability(code_of("DeviceBusy").unwrap()).is_err());
    }

    #[test]
    fn a_cancelled_dialog_refuses() {
        let r = verification(code_of("Canceled").unwrap()).unwrap_err();
        assert!(r.contains("Windows Hello was cancelled"), "{r}");
        assert!(verification(code_of("RetriesExhausted").unwrap()).is_err());
    }

    #[test]
    fn names_map_to_the_winrt_values() {
        assert_eq!(code_of("Verified"), Some(0));
        assert_eq!(code_of("Available"), Some(0));
        assert_eq!(code_of(" Canceled\r"), Some(6));
        assert_eq!(code_of("verified"), None, "PowerShell prints the exact enum name");
        assert_eq!(code_of(""), None);
    }
}
