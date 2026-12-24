//! Where districts and homes stand. Districts sit on a ring round the plaza, each next to the one it is most tied
//! to; the order changes only when a district comes or goes, or once a day when a new order is clearly better.
//! A district keeps its homes where the room map put their desks, shifted onto its own ground, so distance inside
//! a district is still routing.

use std::collections::BTreeMap;
use std::time::Duration;

use super::ties::Ties;
use crate::clock::Ts;

/// The distance between two lots on a street.
pub const PITCH: f64 = 8.0;
/// The ring's radius grows with the districts on it, from this.
const RING_MIN: f64 = 56.0;
const RING_PER_DISTRICT: f64 = 14.0;
/// A new order must cut the ring's cost by this share...
const MIN_DROP: f64 = 0.15;
/// ...and the order holds at least this long.
const HOLD: Duration = Duration::from_secs(24 * 3600);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ring {
    pub order: Vec<String>,
    pub moved_at: Option<Ts>,
}

/// The ring's cost: the ties between districts weighted by how far apart the order puts them.
fn cost(order: &[String], ties: &Ties, now: Ts) -> f64 {
    let n = order.len();
    let mut c = 0.0;
    for i in 0..n {
        for j in i + 1..n {
            let steps = (j - i).min(n - (j - i)) as f64;
            c += ties.score(&order[i], &order[j], now) * steps;
        }
    }
    c
}

/// A greedy chain: start from the first district, then always the unplaced one most tied to the last placed.
fn greedy(ids: &[String], ties: &Ties, now: Ts) -> Vec<String> {
    let mut left: Vec<String> = ids.to_vec();
    let Some(first) = (!left.is_empty()).then(|| left.remove(0)) else { return Vec::new() };
    let mut out = vec![first];
    while !left.is_empty() {
        let last = out.last().cloned().unwrap_or_default();
        let (i, _) = left.iter().enumerate().fold((0, -1.0), |best, (i, d)| {
            let s = ties.score(&last, d, now);
            if s > best.1 { (i, s) } else { best }
        });
        out.push(left.remove(i));
    }
    out
}

impl Ring {
    /// The ring for `ids` now: the same order while it holds, new districts set beside their strongest tie, gone
    /// ones dropped.
    pub fn settle(&mut self, ids: &[String], ties: &Ties, now: Ts) {
        let mut order: Vec<String> = self.order.iter().filter(|d| ids.contains(d)).cloned().collect();
        let mut sorted: Vec<String> = ids.to_vec();
        sorted.sort();
        let fresh: Vec<String> = sorted.into_iter().filter(|d| !order.contains(d)).collect();
        for d in &fresh {
            let at = order
                .iter()
                .enumerate()
                .map(|(i, o)| (i, ties.score(o, d, now)))
                .filter(|(_, s)| *s > 0.0)
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map_or(order.len(), |(i, _)| i + 1);
            order.insert(at, d.clone());
        }
        let due = self.moved_at.is_none_or(|t| now >= t.plus(HOLD));
        if due {
            let better = greedy(&order, ties, now);
            let (was, now_cost) = (cost(&order, ties, now), cost(&better, ties, now));
            if was > 0.0 && now_cost < was * (1.0 - MIN_DROP) {
                order = better;
                self.moved_at = Some(now);
            }
        }
        if self.order != order && self.moved_at.is_none() {
            self.moved_at = Some(now);
        }
        self.order = order;
    }

    /// Each district's centre on the ring.
    pub fn centres(&self) -> BTreeMap<String, (f64, f64)> {
        let n = self.order.len().max(1) as f64;
        let r = RING_MIN.max(RING_PER_DISTRICT * n);
        self.order
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let a = std::f64::consts::TAU * i as f64 / n;
                (d.clone(), (round(r * a.sin()), round(-r * a.cos())))
            })
            .collect()
    }
}

fn round(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// The point of the room map a district's centre stands for: the first desk it had, kept for the core's life so a
/// pin never moves its neighbours.
pub fn anchor(desks: &[(String, Option<(f64, f64)>)]) -> Option<(f64, f64)> {
    desks.iter().find_map(|(_, d)| *d)
}

/// A district's homes: each session's room desk shifted by `anchor` onto the district's centre, so distances on
/// the room map are distances in the town; a session with no desk yet gets the next lot along its street.
pub fn homes(
    centre: (f64, f64),
    anchor: (f64, f64),
    desks: &[(String, Option<(f64, f64)>)],
) -> BTreeMap<String, (f64, f64)> {
    let mut out = BTreeMap::new();
    let mut far = desks.iter().filter_map(|(_, d)| d.map(|d| d.0 - anchor.0)).fold(0.0_f64, f64::max);
    for (id, desk) in desks {
        let at = match desk {
            Some((x, z)) => (centre.0 + x - anchor.0, centre.1 + z - anchor.1),
            None => {
                far += PITCH;
                (centre.0 + far, centre.1)
            }
        };
        out.insert(id.clone(), (round(at.0), round(at.1)));
    }
    out
}

/// The room-map desk a town lot stands for: the inverse of `homes` for a pin.
pub fn desk_for(centre: (f64, f64), anchor: (f64, f64), lot: (f64, f64)) -> (f64, f64) {
    (lot.0 - centre.0 + anchor.0, lot.1 - centre.1 + anchor.1)
}

/// A district's colour: a hue fixed by its id, the same on every machine.
pub fn hue(id: &str) -> String {
    let h = crate::domain::ops::resident::pool::hash(id) % 360;
    let (r, g, b) = hsl(h as f64, 0.45, 0.62);
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn hsl(h: f64, s: f64, l: f64) -> (u8, u8, u8) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    (to(r), to(g), to(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(h: u64) -> Ts {
        Ts::from_unix_ms(1_800_000_000_000).plus(Duration::from_secs(h * 3600))
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_new_district_stands_beside_its_strongest_tie() {
        let mut ties = Ties::default();
        ties.add("a", "d", 5.0, t(0));
        let mut ring = Ring::default();
        ring.settle(&ids(&["a", "b", "c"]), &ties, t(0));
        ring.settle(&ids(&["a", "b", "c", "d"]), &ties, t(1));
        assert_eq!(ring.order, ids(&["a", "d", "b", "c"]));
    }

    #[test]
    fn the_order_holds_for_a_day_then_moves_only_when_clearly_better() {
        let mut ties = Ties::default();
        let mut ring = Ring::default();
        ring.settle(&ids(&["a", "b", "c", "d"]), &ties, t(0));
        let first = ring.order.clone();
        ties.add("a", "c", 10.0, t(1));
        ring.settle(&ids(&["a", "b", "c", "d"]), &ties, t(2));
        assert_eq!(ring.order, first, "inside the day the order holds");
        ring.settle(&ids(&["a", "b", "c", "d"]), &ties, t(25));
        let at = |d: &str| ring.order.iter().position(|x| x == d).unwrap() as i64;
        assert_eq!((at("a") - at("c")).abs() % 2, 1, "a and c side by side once the day passed: {:?}", ring.order);
    }

    #[test]
    fn homes_keep_the_room_maps_distances() {
        let desks =
            vec![("kai".to_string(), Some((10.0, 4.0))), ("ren".into(), Some((18.0, 4.0))), ("sora".into(), None)];
        let h = homes((100.0, 0.0), anchor(&desks).unwrap(), &desks);
        assert_eq!(h["kai"], (100.0, 0.0));
        assert_eq!(h["ren"], (108.0, 0.0), "8 m apart on the map, 8 m apart in the town");
        assert_eq!(h["sora"], (116.0, 0.0), "no desk yet: the next lot along");
        assert_eq!(desk_for((100.0, 0.0), (10.0, 4.0), (108.0, 0.0)), (18.0, 4.0));
        let moved = vec![("kai".to_string(), Some((14.0, 4.0))), ("ren".into(), Some((18.0, 4.0)))];
        assert_eq!(homes((100.0, 0.0), (10.0, 4.0), &moved)["ren"], (108.0, 0.0), "a pin moves no neighbour");
    }

    #[test]
    fn a_districts_hue_is_fixed() {
        assert_eq!(hue("loom"), hue("loom"));
        assert_eq!(hue("loom").len(), 7);
    }
}
