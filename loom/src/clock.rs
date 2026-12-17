//! The only place that reads the wall clock. Everything else takes a `Ts` from a `Clock`.

use std::cell::Cell;
use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, UtcOffset};

use crate::error::{Error, Result};

/// A UTC instant, written as RFC 3339 with milliseconds so text order is time order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ts(OffsetDateTime);

impl Ts {
    pub fn from_unix_ms(ms: i64) -> Ts {
        let dt = OffsetDateTime::from_unix_timestamp_nanos(ms as i128 * 1_000_000).expect("timestamp in range");
        Ts(dt)
    }

    pub fn unix_ms(self) -> i64 {
        (self.0.unix_timestamp_nanos() / 1_000_000) as i64
    }

    pub fn plus(self, d: Duration) -> Ts {
        Ts::from_unix_ms(self.unix_ms() + d.as_millis() as i64)
    }

    pub fn minus(self, d: Duration) -> Ts {
        Ts::from_unix_ms(self.unix_ms() - d.as_millis() as i64)
    }

    /// Whole seconds from `earlier` to `self`, never negative.
    pub fn secs_since(self, earlier: Ts) -> i64 {
        ((self.unix_ms() - earlier.unix_ms()) / 1000).max(0)
    }
}

impl fmt::Display for Ts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let d = self.0;
        write!(
            f,
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
            d.year(),
            u8::from(d.month()),
            d.day(),
            d.hour(),
            d.minute(),
            d.second(),
            d.millisecond()
        )
    }
}

impl FromStr for Ts {
    type Err = Error;
    fn from_str(s: &str) -> Result<Ts> {
        let dt = OffsetDateTime::parse(s, &Rfc3339)
            .map_err(|e| Error::usage(format!("not an RFC 3339 timestamp: {s} ({e})")))?;
        Ok(Ts::from_unix_ms((dt.to_offset(UtcOffset::UTC).unix_timestamp_nanos() / 1_000_000) as i64))
    }
}

impl Serialize for Ts {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Ts {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Ts, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

pub trait Clock {
    fn now(&self) -> Ts;

    /// A clock another thread can own that reads the same time (CER-566: `loom serve`'s read connections), or none
    /// when this one can't be handed over; the server then reads on its database thread as before.
    fn detached(&self) -> Option<Box<dyn Clock + Send>> {
        None
    }
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Ts {
        let ms = (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64;
        Ts::from_unix_ms(ms)
    }

    fn detached(&self) -> Option<Box<dyn Clock + Send>> {
        Some(Box::new(SystemClock))
    }
}

/// A clock tests move by hand.
pub struct FixedClock(Cell<Ts>);

impl FixedClock {
    pub fn new(at: Ts) -> FixedClock {
        FixedClock(Cell::new(at))
    }

    pub fn advance(&self, d: Duration) {
        self.0.set(self.0.get().plus(d));
    }
}

impl Clock for FixedClock {
    fn now(&self) -> Ts {
        self.0.get()
    }

    /// A copy at the same instant: `advance` on this clock does not move it.
    fn detached(&self) -> Option<Box<dyn Clock + Send>> {
        Some(Box::new(FixedClock::new(self.0.get())))
    }
}

/// `LOOM_NOW` (RFC 3339) pins the clock: the team hub's own commands, on the hub's database. A laptop's database
/// takes `for_db`.
pub fn from_env() -> Result<Box<dyn Clock>> {
    match std::env::var("LOOM_NOW") {
        Ok(s) if !s.is_empty() => Ok(Box::new(FixedClock::new(s.parse()?))),
        _ => Ok(Box::new(SystemClock)),
    }
}

/// The clock for a process on the database `db`: `LOOM_NOW` pins it only on a scratch database
/// (`store::is_scratch`), where process-level tests and a source build use it. On the live database it is ignored
/// and the system clock decides, so a grant past its expiry, or any other time the owner's authority hangs on, can't
/// be moved by the environment.
pub fn for_db(db: &std::path::Path) -> Result<Box<dyn Clock>> {
    match std::env::var("LOOM_NOW") {
        Ok(s) if !s.is_empty() && crate::store::is_scratch(db) => Ok(Box::new(FixedClock::new(s.parse()?))),
        Ok(s) if !s.is_empty() => {
            eprintln!("loom: LOOM_NOW is ignored on {}, which is not a scratch database: the system clock is used", db.display());
            Ok(Box::new(SystemClock))
        }
        _ => Ok(Box::new(SystemClock)),
    }
}

/// "90s", "15m", "24h", "7d"; a bare number is seconds.
pub fn parse_duration(s: &str) -> Result<Duration> {
    let s = s.trim();
    let (num, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()));
    let n: u64 = num.parse().map_err(|_| Error::usage(format!("not a duration: {s:?}")))?;
    let secs = match unit {
        "" | "s" => n,
        "m" => n * 60,
        "h" => n * 3600,
        "d" => n * 86_400,
        _ => return Err(Error::usage(format!("not a duration: {s:?} (use s, m, h or d)"))),
    };
    Ok(Duration::from_secs(secs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ts_round_trips_and_sorts_as_text() {
        let a: Ts = "2026-11-03T10:00:00Z".parse().unwrap();
        assert_eq!(a.to_string(), "2026-11-03T10:00:00.000Z");
        let b = a.plus(Duration::from_millis(1500));
        assert_eq!(b.to_string(), "2026-11-03T10:00:01.500Z");
        assert!(a.to_string() < b.to_string());
        let c: Ts = "2026-11-03T12:00:00+02:00".parse().unwrap();
        assert_eq!(c, a);
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("15m").unwrap(), Duration::from_secs(900));
        assert_eq!(parse_duration("24h").unwrap(), Duration::from_secs(86_400));
        assert!(parse_duration("5 weeks").is_err());
    }
}
