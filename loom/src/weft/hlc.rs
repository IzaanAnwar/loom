//! The hybrid logical clock an author stamps on its ops (spec §5.1): RFC 3339 milliseconds, a dot, a 6-digit
//! zero-padded counter (`2026-12-17T09:14:03.120Z.000003`). A display and causality hint only: no decision reads it;
//! the hub's `hub_at` is the only clock (§5.4).

/// One HLC reading: milliseconds since the Unix epoch and a counter within that millisecond.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hlc {
    pub millis: i64,
    pub counter: u32,
}

const MAX_COUNTER: u32 = 999_999;

impl Hlc {
    /// The next reading for a local event at wall time `now_ms`: the wall clock when it moved past the last reading,
    /// else the last reading's millisecond with the counter raised (rolling into the next millisecond at its limit).
    pub fn tick(self, now_ms: i64) -> Hlc {
        if now_ms > self.millis { Hlc { millis: now_ms, counter: 0 } } else { self.bump() }
    }

    /// The reading after receiving `remote` at wall time `now_ms`: later than both.
    pub fn receive(self, remote: Hlc, now_ms: i64) -> Hlc {
        let top = self.max(remote);
        if now_ms > top.millis { Hlc { millis: now_ms, counter: 0 } } else { top.bump() }
    }

    fn bump(self) -> Hlc {
        if self.counter < MAX_COUNTER {
            Hlc { millis: self.millis, counter: self.counter + 1 }
        } else {
            Hlc { millis: self.millis + 1, counter: 0 }
        }
    }

    /// The wire form.
    pub fn format(&self) -> String {
        let (days, ms_of_day) = (self.millis.div_euclid(86_400_000), self.millis.rem_euclid(86_400_000));
        let (y, m, d) = civil_from_days(days);
        let (h, rest) = (ms_of_day / 3_600_000, ms_of_day % 3_600_000);
        let (min, rest) = (rest / 60_000, rest % 60_000);
        let (s, ms) = (rest / 1000, rest % 1000);
        format!("{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{s:02}.{ms:03}Z.{:06}", self.counter)
    }

    /// Reads the wire form; anything else is None.
    pub fn parse(s: &str) -> Option<Hlc> {
        let (time, counter) = s.split_at_checked(24)?;
        if !super::id::millis_utc(time) {
            return None;
        }
        let counter = counter.strip_prefix('.')?;
        if counter.len() != 6 || !counter.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let n = |a: usize, b: usize| time[a..b].parse::<i64>().ok();
        let (y, m, d) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
        let (h, min, sec, ms) = (n(11, 13)?, n(14, 16)?, n(17, 19)?, n(20, 23)?);
        if !(1..=12).contains(&m) || d < 1 || d > days_in_month(y, m) || h > 23 || min > 59 || sec > 59 {
            return None;
        }
        let millis = days_from_civil(y, m, d) * 86_400_000 + ((h * 60 + min) * 60 + sec) * 1000 + ms;
        Some(Hlc { millis, counter: counter.parse().ok()? })
    }
}

/// A timestamp in the wire's one form, `YYYY-MM-DDTHH:MM:SS.mmmZ`, from milliseconds since the Unix epoch.
pub fn format_ts(millis: i64) -> String {
    let f = Hlc { millis, counter: 0 }.format();
    f[..24].to_string()
}

/// Milliseconds since the Unix epoch of a timestamp in the wire's one form; anything else is None.
pub fn parse_ts(s: &str) -> Option<i64> {
    if s.len() != 24 {
        return None;
    }
    Hlc::parse(&format!("{s}.000000")).map(|h| h.millis)
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (H. Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wire_form_round_trips() {
        let h = Hlc::parse("2026-12-17T09:14:03.120Z.000003").unwrap();
        assert_eq!(h.counter, 3);
        assert_eq!(h.format(), "2026-12-17T09:14:03.120Z.000003");
        assert_eq!(Hlc { millis: 0, counter: 0 }.format(), "1970-01-01T00:00:00.000Z.000000");
        assert_eq!(Hlc::parse("2024-02-29T23:59:59.999Z.999999").unwrap().format(), "2024-02-29T23:59:59.999Z.999999");
        for bad in [
            "2026-12-17T09:14:03.120Z",
            "2026-12-17T09:14:03.120Z.3",
            "2026-12-17T09:14:03Z.000003",
            "2025-02-29T00:00:00.000Z.000000",
            "2026-13-01T00:00:00.000Z.000000",
            "2026-12-17T24:00:00.000Z.000000",
            "2026-12-17T09:14:03.120Z.00000a",
        ] {
            assert_eq!(Hlc::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn readings_only_move_forward() {
        let h = Hlc::parse("2026-12-17T09:14:03.120Z.000003").unwrap();
        assert_eq!(h.tick(h.millis + 5), Hlc { millis: h.millis + 5, counter: 0 }, "the wall clock moved on");
        assert_eq!(h.tick(h.millis - 1000), Hlc { millis: h.millis, counter: 4 }, "a clock that went back");
        let full = Hlc { millis: 10, counter: 999_999 };
        assert_eq!(full.tick(5), Hlc { millis: 11, counter: 0 }, "the counter rolls into the next millisecond");
        let remote = Hlc { millis: h.millis + 50, counter: 7 };
        assert_eq!(h.receive(remote, h.millis), Hlc { millis: h.millis + 50, counter: 8 }, "past a later remote");
        assert_eq!(h.receive(remote, h.millis + 60), Hlc { millis: h.millis + 60, counter: 0 });
        assert!(h < h.tick(0));
    }

    #[test]
    fn timestamps_have_one_form() {
        let t = parse_ts("2026-12-17T09:14:03.120Z").unwrap();
        assert_eq!(format_ts(t), "2026-12-17T09:14:03.120Z");
        assert_eq!(parse_ts("2026-12-17T09:14:03Z"), None);
        assert_eq!(parse_ts("2026-12-17T09:14:03.120Z.000001"), None);
    }
}
