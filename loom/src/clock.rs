//! The only place that reads the wall clock. Everything else takes a `Ts` from a `Clock`.

use std::cell::Cell;
use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, UtcOffset};

use crate::error::{Error, Result};

pub const MINUTE_MS: i64 = 60_000;
pub const HOUR_MS: i64 = 60 * MINUTE_MS;
pub const DAY_MS: i64 = 24 * HOUR_MS;

/// A UTC instant, written as RFC 3339 with milliseconds so text order is time order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ts(OffsetDateTime);

impl Ts {
    pub fn from_unix_ms(ms: i64) -> Ts {
        let dt = OffsetDateTime::from_unix_timestamp_nanos(ms as i128 * 1_000_000).expect("timestamp in range");
        Ts(dt)
    }

    /// An HTTP `Date` header's time (`Tue, 23 Dec 2026 09:35:10 GMT`), as a server's clock read it.
    pub fn from_http_date(text: &str) -> Option<Ts> {
        let format = time::macros::format_description!(
            "[weekday repr:short], [day] [month repr:short] [year] [hour]:[minute]:[second] GMT"
        );
        Some(Ts(time::PrimitiveDateTime::parse(text.trim(), format).ok()?.assume_utc()))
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

    /// The time at `offset_minutes` east of UTC, as people read it: `25 Dec 16:41`.
    pub fn local_text(self, offset_minutes: i16) -> String {
        let offset = UtcOffset::from_whole_seconds(i32::from(offset_minutes) * 60).unwrap_or(UtcOffset::UTC);
        let d = self.0.to_offset(offset);
        let month = &d.month().to_string()[..3];
        format!("{} {month} {:02}:{:02}", d.day(), d.hour(), d.minute())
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

impl schemars::JsonSchema for Ts {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Ts".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"type": "string", "format": "date-time"})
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

    /// A clock another thread can own that reads the same time (`loom serve`'s read connections), or none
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

/// `LOOM_NOW` (RFC 3339) pins the clock; process-level tests use it instead of the wall clock.
pub fn from_env() -> Result<Box<dyn Clock>> {
    match std::env::var("LOOM_NOW") {
        Ok(s) if !s.is_empty() => Ok(Box::new(FixedClock::new(s.parse()?))),
        _ => Ok(Box::new(SystemClock)),
    }
}

/// The wall clock as a `SystemTime`, for comparing with file times.
pub fn file_now() -> std::time::SystemTime {
    std::time::SystemTime::now()
}

/// A length of time as a label says it: "40m", "3h", "2d"; under a minute is "1m", and up to two days reads in hours.
pub fn span(ms: i64) -> String {
    let minutes = (ms / MINUTE_MS).max(1);
    match minutes {
        ..60 => format!("{minutes}m"),
        60..2880 => format!("{}h", minutes / 60),
        _ => format!("{}d", minutes / (DAY_MS / MINUTE_MS)),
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
    #[test]
    fn an_http_date_reads_as_its_time() {
        let at = super::Ts::from_http_date("Tue, 23 Dec 2026 09:35:10 GMT").unwrap();
        assert_eq!(at, "2026-12-23T09:35:10Z".parse().unwrap());
        assert_eq!(super::Ts::from_http_date("2026-12-23T09:35:10Z"), None);
    }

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
    fn a_span_reads_in_the_largest_unit_that_fits() {
        let table = [
            (0, "1m"),
            (59_999, "1m"),
            (40 * MINUTE_MS, "40m"),
            (HOUR_MS - 1, "59m"),
            (HOUR_MS, "1h"),
            (47 * HOUR_MS + 59 * MINUTE_MS, "47h"),
            (2 * DAY_MS, "2d"),
            (9 * DAY_MS + HOUR_MS, "9d"),
        ];
        for (ms, label) in table {
            assert_eq!(span(ms), label, "{ms}");
        }
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("15m").unwrap(), Duration::from_secs(900));
        assert_eq!(parse_duration("24h").unwrap(), Duration::from_secs(86_400));
        assert!(parse_duration("5 weeks").is_err());
    }
}
