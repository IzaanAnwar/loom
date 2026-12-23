//! Where desks go: the floor's lot grid, and a seating that puts close collaborators near each other.

use serde::{Deserialize, Serialize};

/// The distance between lot centres, in metres (a cubicle and its aisle).
pub const PITCH: f64 = 6.6;
/// Two desks closer than this are on one lot.
pub const SAME_SPOT: f64 = PITCH / 2.0;
/// The most lots a desk may stand from the origin, either way.
pub const LOTS_MAX: f64 = 30.0;
/// The pull of the room's centre on each desk, against the pull of its peers: keeps the room compact.
const CENTRE_PULL: f64 = 0.04;

/// A point on the floor, in metres.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Spot {
    pub x: f64,
    pub z: f64,
}

impl Spot {
    pub fn distance(self, other: Spot) -> f64 {
        (self.x - other.x).hypot(self.z - other.z)
    }
}

/// The centre of the lot nearest (x, z): every desk stands on one.
pub fn snap(x: f64, z: f64) -> Spot {
    let lot = |v: f64| (v / PITCH).round().clamp(0.0, LOTS_MAX) * PITCH;
    Spot { x: lot(x), z: lot(z) }
}

/// The lot grid for `n` desks: 3×2 up to 4, else ⌈√(1.5n)⌉ columns and rows until at least 2 lots are free.
pub fn grid(n: usize) -> (usize, usize) {
    if n <= 4 {
        return (3, 2);
    }
    let cols = (1.5 * n as f64).sqrt().ceil() as usize;
    (cols, (n + 2).div_ceil(cols))
}

/// The desk spots for `n` desks, row by row from the back-left lot at the origin.
pub fn spots(n: usize) -> Vec<Spot> {
    let (cols, rows) = grid(n);
    (0..rows).flat_map(|r| (0..cols).map(move |c| Spot { x: c as f64 * PITCH, z: r as f64 * PITCH })).collect()
}

/// The middle of the lot grid for `n` desks.
pub fn centre(n: usize) -> Spot {
    let (cols, rows) = grid(n);
    Spot { x: (cols - 1) as f64 * PITCH / 2.0, z: (rows - 1) as f64 * PITCH / 2.0 }
}

/// A seating: each desk's place (none until seated), which are pinned, and the weight of each pair.
#[derive(Clone, Debug)]
pub struct Seating {
    pub at: Vec<Option<Spot>>,
    pub pinned: Vec<bool>,
    /// Symmetric, zero on the diagonal.
    pub w: Vec<Vec<f64>>,
    pub spots: Vec<Spot>,
    pub centre: Spot,
}

/// One change that lowers the cost: a swap of two unpinned desks, or one desk moved to a free spot.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub moves: Vec<(usize, Spot)>,
    pub cost: f64,
}

impl Seating {
    /// Σ w × distance over seated pairs, plus each desk's pull to the centre, in lots.
    pub fn cost(&self) -> f64 {
        cost_of(&self.at, &self.w, self.centre)
    }

    /// Spots no desk is on.
    pub fn free(&self) -> Vec<Spot> {
        let taken: Vec<Spot> = self.at.iter().flatten().copied().collect();
        self.spots.iter().copied().filter(|s| taken.iter().all(|t| t.distance(*s) >= SAME_SPOT)).collect()
    }

    /// Seats every unseated desk at the free spot that costs least, the most connected first; nobody moves.
    pub fn seat_new(&mut self) -> Vec<usize> {
        let mut new: Vec<usize> = (0..self.at.len()).filter(|i| self.at[*i].is_none()).collect();
        let ties = |i: usize| -> f64 { self.w[i].iter().sum() };
        new.sort_by(|a, b| ties(*b).total_cmp(&ties(*a)).then(a.cmp(b)));
        for &i in &new {
            let free = self.free();
            let spot = free
                .iter()
                .copied()
                .min_by(|a, b| self.cost_at(i, *a).total_cmp(&self.cost_at(i, *b)))
                .unwrap_or_else(|| self.overflow());
            self.at[i] = Some(spot);
        }
        new
    }

    /// The cheapest single step from here, if any lowers the cost.
    pub fn best_step(&self) -> Option<Step> {
        let now = self.cost();
        let mut best: Option<Step> = None;
        let mut consider = |moves: Vec<(usize, Spot)>| {
            let mut at = self.at.clone();
            for (i, s) in &moves {
                at[*i] = Some(*s);
            }
            let cost = cost_of(&at, &self.w, self.centre);
            if cost < now && best.as_ref().is_none_or(|b| cost < b.cost) {
                best = Some(Step { moves, cost });
            }
        };
        let movable: Vec<(usize, Spot)> = self
            .at
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.pinned[*i])
            .filter_map(|(i, s)| s.map(|s| (i, s)))
            .collect();
        for (n, &(i, si)) in movable.iter().enumerate() {
            for &(j, sj) in &movable[n + 1..] {
                consider(vec![(i, sj), (j, si)]);
            }
        }
        let free = self.free();
        for &(i, _) in &movable {
            for &s in &free {
                consider(vec![(i, s)]);
            }
        }
        best
    }

    /// What desk `i` adds to the cost at `spot`, against the desks already seated.
    fn cost_at(&self, i: usize, spot: Spot) -> f64 {
        let peers: f64 = self
            .at
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .filter_map(|(j, s)| s.map(|s| self.w[i][j] * spot.distance(s)))
            .sum();
        (peers + CENTRE_PULL * spot.distance(self.centre)) / PITCH
    }

    /// A spot past the grid's last row, for a room fuller than its grid.
    fn overflow(&self) -> Spot {
        let back = self.at.iter().flatten().chain(&self.spots).map(|s| s.z).fold(0.0, f64::max);
        let x = self.at.iter().flatten().filter(|s| s.z > back - SAME_SPOT).count() as f64 * PITCH;
        Spot { x, z: back + PITCH }
    }
}

fn cost_of(at: &[Option<Spot>], w: &[Vec<f64>], centre: Spot) -> f64 {
    let mut cost = 0.0;
    for (i, a) in at.iter().enumerate() {
        let Some(a) = a else { continue };
        cost += CENTRE_PULL * a.distance(centre);
        for (j, b) in at.iter().enumerate().skip(i + 1) {
            if let Some(b) = b {
                cost += w[i][j] * a.distance(*b);
            }
        }
    }
    cost / PITCH
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seating(n: usize, w: &[(usize, usize, f64)]) -> Seating {
        let mut m = vec![vec![0.0; n]; n];
        for &(a, b, x) in w {
            m[a][b] = x;
            m[b][a] = x;
        }
        Seating { at: vec![None; n], pinned: vec![false; n], w: m, spots: spots(n), centre: centre(n) }
    }

    #[test]
    fn a_point_snaps_to_its_lot() {
        assert_eq!(snap(2.0, 7.0), Spot { x: 0.0, z: PITCH });
        assert_eq!(snap(4.0, -9.0), Spot { x: PITCH, z: 0.0 });
        assert_eq!(snap(1e6, 0.0).x, LOTS_MAX * PITCH);
    }

    #[test]
    fn the_grid_grows_with_the_room() {
        assert_eq!(grid(3), (3, 2));
        assert_eq!(grid(5), (3, 3));
        assert_eq!(grid(20), (6, 4));
        assert_eq!(spots(20).len(), 24);
        assert_eq!(spots(2)[4], Spot { x: PITCH, z: PITCH });
    }

    #[test]
    fn close_collaborators_sit_side_by_side() {
        let mut s = seating(4, &[(0, 1, 0.9), (2, 3, 0.9), (0, 2, 0.05)]);
        s.seat_new();
        let d = |a: usize, b: usize| s.at[a].unwrap().distance(s.at[b].unwrap());
        assert!(d(0, 1) <= PITCH + 1e-9, "{:?}", s.at);
        assert!(d(2, 3) <= PITCH + 1e-9, "{:?}", s.at);
    }

    #[test]
    fn a_new_desk_moves_nobody_and_takes_a_free_spot() {
        let mut s = seating(3, &[(0, 2, 0.9)]);
        s.at[0] = Some(spots(3)[0]);
        s.at[1] = Some(spots(3)[1]);
        let seated = s.seat_new();
        assert_eq!(seated, vec![2]);
        assert_eq!(s.at[0], Some(spots(3)[0]));
        assert_eq!(s.at[1], Some(spots(3)[1]));
        assert_eq!(s.at[2], Some(spots(3)[3]), "beside desk 0, the free spot nearest it");
    }

    #[test]
    fn a_pinned_desk_never_moves_and_its_spot_is_taken() {
        let mut s = seating(3, &[(0, 1, 0.95)]);
        s.at = vec![Some(spots(3)[0]), Some(spots(3)[5]), Some(spots(3)[1])];
        s.pinned = vec![true, false, false];
        let step = s.best_step().unwrap();
        assert!(step.moves.iter().all(|(i, _)| *i != 0), "{step:?}");
        s.at[0] = Some(Spot { x: spots(3)[4].x + 0.4, z: spots(3)[4].z });
        assert!(!s.free().contains(&spots(3)[4]), "a free-placed pin takes the spot it stands on");
    }

    #[test]
    fn a_step_moves_at_most_two_desks_and_lowers_the_cost() {
        let mut s = seating(5, &[(0, 4, 1.0), (1, 2, 0.2)]);
        s.at = (0..5).map(|i| Some(spots(5)[i * 2])).collect();
        let before = s.cost();
        let step = s.best_step().unwrap();
        assert!(step.moves.len() <= 2 && step.cost < before, "{step:?}");
    }

    #[test]
    fn a_full_grid_seats_past_its_last_row() {
        let mut s = seating(3, &[]);
        s.spots.truncate(2);
        s.seat_new();
        assert!(s.at.iter().all(Option::is_some));
        assert_eq!(s.at[2].unwrap(), Spot { x: 2.0 * PITCH, z: PITCH });
    }
}
