//! A device's hash chain (spec §5.1 `prev_author`, §9.6, CORE-008): each op names the device's previous op by `cid`
//! and counts `author_seq` up by one. The device checks the hub's log of its own ops against the chain it built: a
//! missing op is a gap, two ops at one position (or one whose `prev_author` isn't the op before it) a fork. A device
//! restored from a backup re-enrolls under a new device id with a fresh chain, so it is never a fork of the old one.

use std::collections::BTreeMap;

use serde_json::Value;

use super::id;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChainError {
    /// `author_seq` values missing from the hub's log between two the device made.
    Gap { after: u64, next: u64 },
    /// Two different ops at one `author_seq`.
    Fork { author_seq: u64 },
    /// `prev_author` doesn't name the op before it.
    Broken { author_seq: u64 },
    /// An op without the fields the chain needs.
    Malformed,
}

/// Checks the hub's records of `device`'s ops (submissions, in any order): consecutive `author_seq` from the first
/// one held, each `prev_author` the `cid` of the op before it. Returns the last `author_seq` held.
pub fn check(records: &[Value], device: &str) -> Result<u64, ChainError> {
    let mut by_seq: BTreeMap<u64, (String, Option<String>)> = BTreeMap::new();
    for sub in records.iter().filter(|s| s.pointer("/author/device").and_then(Value::as_str) == Some(device)) {
        let seq = sub.get("author_seq").and_then(Value::as_u64).ok_or(ChainError::Malformed)?;
        let cid = id::cid(sub).map_err(|_| ChainError::Malformed)?;
        let prev = sub.get("prev_author").and_then(Value::as_str).map(str::to_string);
        match by_seq.get(&seq) {
            Some((c, _)) if *c != cid => return Err(ChainError::Fork { author_seq: seq }),
            Some(_) => {}
            None => {
                by_seq.insert(seq, (cid, prev));
            }
        }
    }
    let mut last: Option<(u64, String)> = None;
    for (seq, (cid, prev)) in &by_seq {
        match &last {
            None => {
                // The chain's start: the device's first op names nothing.
                if *seq == 1 && prev.is_some() {
                    return Err(ChainError::Broken { author_seq: *seq });
                }
                if *seq > 1 {
                    return Err(ChainError::Gap { after: 0, next: *seq });
                }
            }
            Some((ls, lc)) => {
                if *seq != ls + 1 {
                    return Err(ChainError::Gap { after: *ls, next: *seq });
                }
                if prev.as_deref() != Some(lc.as_str()) {
                    return Err(ChainError::Broken { author_seq: *seq });
                }
            }
        }
        last = Some((*seq, cid.clone()));
    }
    Ok(last.map_or(0, |(s, _)| s))
}
