//! A measure's definition as a table: each case a small log, and what the measure counts on it. The tables are the
//! measures' spec; a case raised by a review names its finding.

use crate::common::Env;
use crate::log::{Log, row};

/// The window every case is measured over: three days from the log's start, in minutes.
pub const WINDOW_END: f64 = 3.0 * 24.0 * 60.0;

pub struct Case {
    name: &'static str,
    log: fn(&mut Log),
    seen: u64,
    /// The lowest count the log allows, when part of `seen` rests on an estimate.
    seen_low: Option<u64>,
    parts: &'static [(&'static str, u64)],
}

/// A case: on the log `log` writes, the measure counts `seen`, with these parts.
pub fn case(name: &'static str, log: fn(&mut Log), seen: u64, parts: &'static [(&'static str, u64)]) -> Case {
    Case { name, log, seen, seen_low: None, parts }
}

impl Case {
    /// The case's count is a range: at least `low`, at most `seen`.
    pub fn at_least(mut self, low: u64) -> Case {
        self.seen_low = Some(low);
        self
    }
}

/// Measures each case on a scratch store of its own and fails naming every case whose count differs.
pub fn check(id: &str, cases: Vec<Case>) {
    let mut wrong = Vec::new();
    for (n, c) in cases.iter().enumerate() {
        let mut log = Log::default();
        (c.log)(&mut log);
        let r = log.measured(&mut Env::new(&format!("replay-{}-{n}", id.replace('.', "-"))), WINDOW_END);
        let got = row(&r, id);
        let parts: Vec<(&str, u64)> =
            c.parts.iter().map(|(k, _)| (*k, got.parts.get(*k).copied().unwrap_or(u64::MAX))).collect();
        if (got.seen, got.seen_low, parts.as_slice()) != (c.seen, c.seen_low, c.parts) {
            wrong.push(format!(
                "  {}: got {} (low {:?}) {parts:?}, the definition says {} (low {:?}) {:?}",
                c.name, got.seen, got.seen_low, c.seen, c.seen_low, c.parts
            ));
        }
    }
    assert!(wrong.is_empty(), "{id}, {} of {} cases differ:\n{}", wrong.len(), cases.len(), wrong.join("\n"));
}
