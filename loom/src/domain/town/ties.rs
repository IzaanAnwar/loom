//! Ties between districts, kept by lazy decay: each pair holds `(score, at)`, and a new fact adds its weight to the
//! score decayed since `at` (a 24 h half-life). Keeping them costs one update per fact, and nothing ever rescans.

use std::collections::BTreeMap;

use crate::clock::Ts;

/// A tie halves every day, so a week-old fact weighs under 1%.
const HALF_LIFE_MS: f64 = 24.0 * 3600.0 * 1000.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ties {
    pairs: BTreeMap<(String, String), (f64, Ts)>,
}

fn key(a: &str, b: &str) -> (String, String) {
    if a <= b { (a.to_string(), b.to_string()) } else { (b.to_string(), a.to_string()) }
}

fn decayed(score: f64, from: Ts, to: Ts) -> f64 {
    let dt = (to.unix_ms() - from.unix_ms()).max(0) as f64;
    score * (-dt / HALF_LIFE_MS * std::f64::consts::LN_2).exp()
}

impl Ties {
    /// Adds a fact of weight `w` between two districts at `at`; a district is never tied to itself.
    pub fn add(&mut self, a: &str, b: &str, w: f64, at: Ts) {
        if a == b {
            return;
        }
        let e = self.pairs.entry(key(a, b)).or_insert((0.0, at));
        let at = at.max(e.1);
        *e = (decayed(e.0, e.1, at) + w, at);
    }

    /// The tie between two districts as of `now`.
    pub fn score(&self, a: &str, b: &str, now: Ts) -> f64 {
        self.pairs.get(&key(a, b)).map_or(0.0, |(s, at)| decayed(*s, *at, now))
    }

    pub fn len(&self) -> usize {
        self.pairs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn t(h: u64) -> Ts {
        Ts::from_unix_ms(1_800_000_000_000).plus(Duration::from_secs(h * 3600))
    }

    #[test]
    fn a_tie_halves_each_day_and_adds_up() {
        let mut ties = Ties::default();
        ties.add("loom", "weft", 1.0, t(0));
        assert!((ties.score("weft", "loom", t(24)) - 0.5).abs() < 1e-9, "either order, half a day later");
        ties.add("weft", "loom", 1.0, t(24));
        assert!((ties.score("loom", "weft", t(24)) - 1.5).abs() < 1e-9);
        assert!(ties.score("loom", "weft", t(24 * 7 + 24)) < 0.015, "a week on, under 1%");
    }

    #[test]
    fn a_district_is_not_tied_to_itself_and_late_facts_do_not_rewind() {
        let mut ties = Ties::default();
        ties.add("loom", "loom", 1.0, t(0));
        assert!(ties.is_empty());
        ties.add("loom", "weft", 1.0, t(10));
        ties.add("loom", "weft", 1.0, t(5));
        assert!((ties.score("loom", "weft", t(10)) - 2.0).abs() < 1e-9, "an older fact counts at the newest time");
    }
}
