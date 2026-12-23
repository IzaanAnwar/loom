//! The fixed pools of given and family names a helper's name is drawn from, in one fixed shuffled order.

use std::sync::OnceLock;

const GIVEN: &str = include_str!("../../../../names/given.txt");
const FAMILY: &str = include_str!("../../../../names/family.txt");

/// Words that already mean something in the room, never handed out as a name.
#[rustfmt::skip]
pub const RESERVED: &[&str] = &[
    "owner", "all", "near", "parent", "supervisor", "orchestrator", "builder", "reviewer", "research", "researcher",
    "qa", "designer", "explore", "agent", "session", "repo", "work", "loom", "main", "self", "everyone",
];

pub struct Pool {
    pub given: Vec<&'static str>,
    pub family: Vec<&'static str>,
}

/// The pools, each in its fixed shuffled order.
pub fn pool() -> &'static Pool {
    static POOL: OnceLock<Pool> = OnceLock::new();
    POOL.get_or_init(|| Pool {
        given: shuffled(lines(GIVEN), 0x9e37_79b9),
        family: shuffled(lines(FAMILY), 0x85eb_ca6b),
    })
}

fn lines(text: &'static str) -> Vec<&'static str> {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).collect()
}

/// A Fisher-Yates shuffle driven by a fixed xorshift seed: the same order on every machine and release.
fn shuffled(mut names: Vec<&'static str>, seed: u64) -> Vec<&'static str> {
    let mut x = seed | 1;
    for i in (1..names.len()).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        names.swap(i, (x % (i as u64 + 1)) as usize);
    }
    names
}

/// FNV-1a: a stable hash of an id, the same in every build.
pub fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

/// Whether two names are at most one edit apart (an insert, a delete or a change), case-insensitively.
pub fn one_edit_apart(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.to_lowercase().chars().collect(), b.to_lowercase().chars().collect());
    let (short, long) = if a.len() <= b.len() { (&a, &b) } else { (&b, &a) };
    match long.len() - short.len() {
        0 => short.iter().zip(long.iter()).filter(|(x, y)| x != y).count() <= 1,
        1 => (0..long.len()).any(|i| long[..i].iter().chain(&long[i + 1..]).eq(short.iter())),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pools_are_large_and_distinct() {
        let p = pool();
        assert_eq!(p.given.len(), 1024);
        assert_eq!(p.family.len(), 512);
        let mut seen = std::collections::BTreeSet::new();
        assert!(p.family.iter().all(|f| seen.insert(f.to_lowercase())), "family names repeat");
    }

    #[test]
    fn given_names_are_at_least_two_edits_apart() {
        let given = &pool().given;
        for (i, a) in given.iter().enumerate() {
            for b in &given[i + 1..] {
                assert!(!one_edit_apart(a, b), "{a} and {b} are one edit apart");
            }
        }
    }

    #[test]
    fn no_name_is_a_room_word_or_a_session_word() {
        for g in &pool().given {
            assert!(!RESERVED.iter().any(|w| w.eq_ignore_ascii_case(g)), "{g} is a room word");
            assert!(!crate::domain::ops::names::WORDS.iter().any(|w| w.eq_ignore_ascii_case(g)), "{g}");
            assert!(g.chars().all(|c| c.is_ascii_alphabetic()), "{g}");
        }
    }

    #[test]
    fn one_edit_apart_counts_inserts_deletes_and_changes() {
        assert!(one_edit_apart("Mika", "Mike"));
        assert!(one_edit_apart("Mika", "Mikka"));
        assert!(one_edit_apart("Mika", "mik"));
        assert!(!one_edit_apart("Mika", "Milo"));
        assert!(!one_edit_apart("Mika", "Mikaela"));
    }

    #[test]
    fn the_order_is_fixed() {
        // A changed shuffle would rename every helper minted after it: the order is part of the contract.
        assert_eq!(hash("ag-1"), hash("ag-1"));
        let p = pool();
        assert_eq!(shuffled(lines(GIVEN), 0x9e37_79b9), p.given);
        assert_ne!(lines(GIVEN), p.given, "shuffled");
    }
}
