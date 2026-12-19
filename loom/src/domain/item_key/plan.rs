//! The ids `loom work rekey` gives the items it moves.

use std::collections::BTreeSet;

use crate::error::Result;

/// The ids `items` get under `key`, in their order. Each keeps its number while that id is free: no other item
/// holds the number under the key, as an id or a label in any spelling (`holder` names who does), and no other item
/// here keeps it. The rest take the next
/// free numbers from `next`, in order, once every kept number is known. An item already under `key`, or named
/// twice, moves once or not at all. Ids keep their number so whoever knew `OLD-850` finds `NEW-850`.
pub fn plan_ids(
    items: &[String],
    key: &str,
    holder: &dyn Fn(&str) -> Result<Option<String>>,
    next: u64,
) -> Result<Vec<(String, String)>> {
    let mut moving: Vec<(&String, String)> = Vec::new();
    for id in items {
        // One spelling of the number everywhere: `ITEM-01` keeps 1, planned, checked, stored and reported as `KEY-1`.
        let (Some((old_key, _)), Some(num)) = (id.rsplit_once('-'), super::number_of(id)) else { continue };
        if old_key != key && !moving.iter().any(|(from, _)| *from == id) {
            moving.push((id, format!("{key}-{num}")));
        }
    }
    let mut claimed: BTreeSet<String> = BTreeSet::new();
    let mut kept: Vec<Option<String>> = Vec::new();
    for (id, same) in &moving {
        let free = !claimed.contains(same) && holder(same)?.is_none_or(|h| h == **id);
        if free {
            claimed.insert(same.clone());
        }
        kept.push(free.then(|| same.clone()));
    }
    let mut next = next.max(1);
    let mut out = Vec::new();
    for ((id, _), kept) in moving.into_iter().zip(kept) {
        let to = match kept {
            Some(to) => to,
            None => loop {
                let candidate = format!("{key}-{next}");
                next += 1;
                if !claimed.contains(&candidate) && holder(&candidate)?.is_none() {
                    break candidate;
                }
            },
        };
        claimed.insert(to.clone());
        out.push((id.clone(), to));
    }
    Ok(out)
}
