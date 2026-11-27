//! CER-574: the server times every route it answers, by its pattern (`/api/work/{id}`, never the id), and keeps the
//! last few hundred times of each (a write is keyed with its method, `POST /api/views`): no request or response body, no query string, no data. `GET /api/perf`, the
//! Settings page's Performance panel and `loom perf` show p50 and p95 per route.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::{MatchedPath, Request, State};
use axum::middleware::Next;
use axum::response::Response;
use serde::{Deserialize, Serialize};

use super::Shared;

/// Times kept per route: enough for a steady p95, small enough to sort on every read.
const KEEP: usize = 512;
/// Meta key the server writes its snapshot to once a minute, for `loom perf`.
pub const META_KEY: &str = "perf.routes";
/// Streams stay open for as long as the page does: their time says nothing about speed.
const UNTIMED: [&str; 2] = ["/api/stream", "/api/room/stream"];

#[derive(Default)]
struct Ring {
    times: Vec<u32>,
    next: usize,
    count: u64,
}

impl Ring {
    fn add(&mut self, micros: u32) {
        if self.times.len() < KEEP {
            self.times.push(micros);
        } else {
            self.times[self.next] = micros;
        }
        self.next = (self.next + 1) % KEEP;
        self.count += 1;
    }
}

#[derive(Default)]
pub struct Perf(Mutex<BTreeMap<String, Ring>>);

/// One route's timings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RouteTiming {
    pub route: String,
    /// Requests answered since the server started.
    pub count: u64,
    /// Over the last `KEEP` requests at most.
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub max_ms: f64,
}

/// Every route's timings, slowest p95 first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub routes: Vec<RouteTiming>,
    /// When the snapshot was taken (written for `loom perf`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<crate::clock::Ts>,
}

fn percentile(sorted: &[u32], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let i = ((sorted.len() as f64 * q).ceil() as usize).saturating_sub(1).min(sorted.len() - 1);
    sorted[i] as f64 / 1000.0
}

impl Perf {
    pub fn record(&self, route: &str, took: Duration) {
        let micros = took.as_micros().min(u32::MAX as u128) as u32;
        if let Ok(mut m) = self.0.lock() {
            m.entry(route.to_string()).or_default().add(micros);
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        let Ok(m) = self.0.lock() else { return Snapshot::default() };
        let mut routes: Vec<RouteTiming> = m
            .iter()
            .map(|(route, ring)| {
                let mut t = ring.times.clone();
                t.sort_unstable();
                RouteTiming {
                    route: route.clone(),
                    count: ring.count,
                    p50_ms: percentile(&t, 0.5),
                    p95_ms: percentile(&t, 0.95),
                    max_ms: percentile(&t, 1.0),
                }
            })
            .collect();
        routes.sort_by(|a, b| b.p95_ms.total_cmp(&a.p95_ms).then(a.route.cmp(&b.route)));
        Snapshot { routes, at: None }
    }
}

/// The middleware: the matched route's pattern and how long its handler took to produce the response.
pub async fn time(State(s): State<Shared>, req: Request, next: Next) -> Response {
    let route = req.extensions().get::<MatchedPath>().map(|p| p.as_str().to_string());
    let method = req.method().clone();
    let started = Instant::now();
    let res = next.run(req).await;
    if let Some(route) = route.filter(|r| r.starts_with("/api/") && !UNTIMED.contains(&r.as_str())) {
        let key = if method == axum::http::Method::GET { route } else { format!("{method} {route}") };
        s.perf.record(&key, started.elapsed());
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_per_route_over_the_last_requests_only() {
        let p = Perf::default();
        for ms in 1..=100u64 {
            p.record("/api/board", Duration::from_millis(ms));
        }
        for _ in 0..KEEP {
            p.record("/api/home", Duration::from_millis(2));
        }
        p.record("/api/home", Duration::from_millis(400));
        let s = p.snapshot();
        let board = s.routes.iter().find(|r| r.route == "/api/board").unwrap();
        assert_eq!((board.count, board.p50_ms, board.p95_ms, board.max_ms), (100, 50.0, 95.0, 100.0));
        let home = s.routes.iter().find(|r| r.route == "/api/home").unwrap();
        assert_eq!(home.count, KEEP as u64 + 1);
        assert_eq!((home.p95_ms, home.max_ms), (2.0, 400.0), "the oldest time made room for the newest");
        assert_eq!(s.routes[0].route, "/api/board", "slowest p95 first");
    }
}
