//! The ids loom vcs and Weft share, as strings on the wire: a working copy `wc_<ULID>`, a change id in jj's letter
//! form (`k`..`z`, 32 letters), an operation id (128 lowercase hex characters) and a fencing epoch (`u64`). A Wait's
//! `resume_ref` names a working copy, a change and an operation with these (`{working_copy, change, op}`).

use serde::{Deserialize, Serialize};

/// A working copy: `wc_` and a 26-character Crockford ULID.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct WcId(String);

/// A change, in jj's reverse-hex letter form (`z` for 0 down to `k` for 15), 32 letters.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ChangeId(String);

/// An operation in loom vcs's op log: 128 lowercase hex characters.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct OpId(String);

/// A working copy's fencing epoch: raised by every lease move; a write under an older one is refused.
pub type Epoch = u64;

/// Why a string is not an id of its kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadId(pub String);

impl std::fmt::Display for BadId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "not a loom vcs id: {}", self.0)
    }
}

fn crockford(s: &str) -> bool {
    s.len() == 26 && s.bytes().all(|b| b.is_ascii_digit() || (b.is_ascii_uppercase() && !b"ILOU".contains(&b)))
}

macro_rules! string_id {
    ($t:ident, $check:expr) => {
        impl $t {
            pub fn parse(s: &str) -> Result<$t, BadId> {
                let ok: fn(&str) -> bool = $check;
                if ok(s) { Ok($t(s.to_string())) } else { Err(BadId(s.to_string())) }
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $t {
            type Error = BadId;
            fn try_from(s: String) -> Result<$t, BadId> {
                $t::parse(&s)
            }
        }

        impl From<$t> for String {
            fn from(id: $t) -> String {
                id.0
            }
        }

        impl std::fmt::Display for $t {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

string_id!(WcId, |s| s.strip_prefix("wc_").is_some_and(crockford));
string_id!(ChangeId, |s| s.len() == 32 && s.bytes().all(|b| (b'k'..=b'z').contains(&b)));
string_id!(OpId, |s| s.len() == 128 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));

/// Where a Wait's `resume` picks up: the working copy, the change and the operation it was armed at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeRef {
    pub working_copy: WcId,
    pub change: ChangeId,
    pub op: OpId,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_have_one_form_each() {
        assert!(WcId::parse("wc_01JFB3X7QK2V9D4M8N6P0R1S2T").is_ok());
        assert!(WcId::parse("wc_01jfb3x7qk2v9d4m8n6p0r1s2t").is_err(), "upper case only");
        assert!(WcId::parse("01JFB3X7QK2V9D4M8N6P0R1S2T").is_err());
        assert!(ChangeId::parse(&"k".repeat(32)).is_ok());
        assert!(ChangeId::parse(&"a".repeat(32)).is_err(), "jj's letters are k to z");
        assert!(ChangeId::parse(&"z".repeat(31)).is_err());
        assert!(OpId::parse(&"0f".repeat(64)).is_ok());
        assert!(OpId::parse(&"0F".repeat(64)).is_err());
    }

    #[test]
    fn a_resume_ref_travels_as_three_strings() {
        let r = ResumeRef {
            working_copy: WcId::parse("wc_01JFB3X7QK2V9D4M8N6P0R1S2T").unwrap(),
            change: ChangeId::parse(&"kz".repeat(16)).unwrap(),
            op: OpId::parse(&"ab".repeat(64)).unwrap(),
        };
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["working_copy"], "wc_01JFB3X7QK2V9D4M8N6P0R1S2T");
        assert_eq!(serde_json::from_value::<ResumeRef>(v).unwrap(), r);
        let bad = serde_json::json!({"working_copy": "wc_x", "change": "kz", "op": "ab"});
        assert!(serde_json::from_value::<ResumeRef>(bad).is_err(), "a malformed id never deserialises");
    }
}
