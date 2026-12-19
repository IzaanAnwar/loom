//! The ids `loom work rekey` gives the items it moves.

use std::collections::BTreeSet;

use crate::error::Result;

/// The ids `items` get under `key`, in their order. Each keeps its number while that id is free: no other item
/// holds it as its id or an alias (`holder` names who does) and no earlier item here took it. Otherwise it takes the
/// next free number from `next`. An item already under `key`, or named twice, moves once or not at all. Ids keep
/// their number so whoever knew `OLD-850` finds `NEW-850`.
pub fn plan_ids(
    items: &[String],
    key: &str,
    holder: &dyn Fn(&str) -> Result<Option<String>>,
    next: u64,
) -> Result<Vec<(String, String)>> {
    let mut claimed: BTreeSet<String> = BTreeSet::new();
    let mut next = next.max(1);
    let mut out: Vec<(String, String)> = Vec::new();
    for id in items {
        let Some((old_key, num)) = id.rsplit_once('-') else { continue };
        if old_key == key || out.iter().any(|(from, _)| from == id) {
            continue;
        }
        let free = |candidate: &str| -> Result<bool> {
            Ok(!claimed.contains(candidate) && holder(candidate)?.is_none_or(|h| h == *id))
        };
        let same = format!("{key}-{num}");
        let to = if free(&same)? {
            same
        } else {
            loop {
                let candidate = format!("{key}-{next}");
                next += 1;
                if free(&candidate)? {
                    break candidate;
                }
            }
        };
        claimed.insert(to.clone());
        out.push((id.clone(), to));
    }
    Ok(out)
}
