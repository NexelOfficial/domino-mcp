//! TIMEDATE conversion using the documented `TimeGMToLocalZone` / `TimeLocalToGM` APIs.
//!
//! Values are exchanged as ISO-8601 strings in UTC (`2024-01-31T12:34:56.78Z`). Date-only and
//! time-only TIMEDATEs (wildcard time / wildcard date) are rendered as `YYYY-MM-DD` and
//! `HH:MM:SS.hh` respectively.

use domino_sys::{TIME, TIMEDATE};

use crate::error::{DominoError, Result};
use crate::runtime::api;

/// `ALLDAY` (misc.h): the time part is a wildcard, i.e. a date-only value.
const ALLDAY: u32 = domino_sys::ALLDAY;
/// `ANYDAY` (misc.h): the date part is a wildcard, i.e. a time-only value. In Innards[1] only
/// the low 24 bits (the Julian day) carry it.
const ANYDAY_MASK: u32 = 0x00FF_FFFF;

pub fn is_zero(td: &TIMEDATE) -> bool {
    td.Innards == [0, 0]
}

/// Renders a TIMEDATE as an ISO-8601 UTC string.
pub fn to_iso(td: &TIMEDATE) -> Option<String> {
    if is_zero(td) {
        return None;
    }
    let date_wild = td.Innards[1] & ANYDAY_MASK == ANYDAY_MASK & domino_sys::ANYDAY;
    let time_wild = td.Innards[0] == ALLDAY;
    let mut t = TIME { GM: *td, zone: 0, dst: 0, ..unsafe { std::mem::zeroed() } };
    // SAFETY: TIME is a plain C struct; TimeGMToLocalZone fills fields from GM using zone/dst.
    let failed = unsafe { api().TimeGMToLocalZone(&mut t) } != 0;
    if failed && !(date_wild || time_wild) {
        return None;
    }
    if time_wild {
        return Some(format!("{:04}-{:02}-{:02}", t.year, t.month, t.day));
    }
    if date_wild {
        return Some(format!("{:02}:{:02}:{:02}.{:02}", t.hour, t.minute, t.second, t.hundredth));
    }
    Some(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:02}Z",
        t.year, t.month, t.day, t.hour, t.minute, t.second, t.hundredth
    ))
}

/// Parses `YYYY-MM-DDTHH:MM:SS[.fff](Z|±HH:MM)` or `YYYY-MM-DD` into a TIMEDATE.
pub fn from_iso(s: &str) -> Result<TIMEDATE> {
    let parsed = parse_iso(s).ok_or_else(|| {
        DominoError::invalid(format!("invalid date/time '{s}': expected ISO-8601 like 2024-01-31T12:00:00Z or 2024-01-31"))
    })?;
    let mut t: TIME = unsafe { std::mem::zeroed() };
    t.year = parsed.year;
    t.month = parsed.month;
    t.day = parsed.day;
    t.zone = 0;
    t.dst = 0;
    match parsed.time {
        Some((h, m, sec, hund, offset_min)) => {
            // Apply the UTC offset by normalizing to UTC through minute arithmetic.
            let total = h * 60 + m - offset_min;
            let day_shift = total.div_euclid(24 * 60);
            let mins = total.rem_euclid(24 * 60);
            t.hour = mins / 60;
            t.minute = mins % 60;
            t.second = sec;
            t.hundredth = hund;
            // SAFETY: valid TIME struct.
            if unsafe { api().TimeLocalToGM(&mut t) } != 0 {
                return Err(DominoError::invalid(format!("date/time '{s}' is out of range")));
            }
            if day_shift != 0 {
                let mut gm = t.GM;
                // SAFETY: TimeDateIncrement adjusts in hundredths of a second.
                unsafe { api().TimeDateIncrement(&mut gm, day_shift * 24 * 3600 * 100) };
                return Ok(gm);
            }
            Ok(t.GM)
        }
        None => {
            t.hour = 12;
            // SAFETY: valid TIME struct.
            if unsafe { api().TimeLocalToGM(&mut t) } != 0 {
                return Err(DominoError::invalid(format!("date '{s}' is out of range")));
            }
            let mut gm = t.GM;
            gm.Innards[0] = ALLDAY;
            Ok(gm)
        }
    }
}

struct ParsedIso {
    year: i32,
    month: i32,
    day: i32,
    time: Option<(i32, i32, i32, i32, i32)>,
}

fn parse_iso(s: &str) -> Option<ParsedIso> {
    let s = s.trim();
    let (date, rest) = match s.find(['T', ' ']) {
        Some(i) => (&s[..i], Some(&s[i + 1..])),
        None => (s, None),
    };
    let mut d = date.split('-');
    let year: i32 = d.next()?.parse().ok()?;
    let month: i32 = d.next()?.parse().ok()?;
    let day: i32 = d.next()?.parse().ok()?;
    if d.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let time = match rest {
        None => None,
        Some(r) => {
            let (clock, offset) = if let Some(c) = r.strip_suffix('Z').or_else(|| r.strip_suffix('z')) {
                (c, 0)
            } else if let Some(i) = r.rfind(['+', '-']).filter(|&i| i >= 5) {
                let sign = if &r[i..i + 1] == "-" { -1 } else { 1 };
                let off = &r[i + 1..];
                let (oh, om) = off.split_once(':').unwrap_or((&off[..2.min(off.len())], &off[2.min(off.len())..]));
                let oh: i32 = oh.parse().ok()?;
                let om: i32 = if om.is_empty() { 0 } else { om.parse().ok()? };
                (&r[..i], sign * (oh * 60 + om))
            } else {
                (r, 0)
            };
            let mut c = clock.split(':');
            let h: i32 = c.next()?.parse().ok()?;
            let m: i32 = c.next()?.parse().ok()?;
            let (sec, hund) = match c.next() {
                Some(sx) => match sx.split_once('.') {
                    Some((a, frac)) => {
                        let mut frac2: String = frac.chars().take(2).collect();
                        while frac2.len() < 2 {
                            frac2.push('0');
                        }
                        (a.parse().ok()?, frac2.parse().ok()?)
                    }
                    None => (sx.parse().ok()?, 0),
                },
                None => (0, 0),
            };
            if !(0..24).contains(&h) || !(0..60).contains(&m) || !(0..61).contains(&sec) {
                return None;
            }
            Some((h, m, sec, hund, offset))
        }
    };
    Some(ParsedIso { year, month, day, time })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso_forms() {
        let p = parse_iso("2024-01-31T12:34:56.789Z").unwrap();
        assert_eq!((p.year, p.month, p.day), (2024, 1, 31));
        assert_eq!(p.time, Some((12, 34, 56, 78, 0)));
        let p = parse_iso("2024-01-31T12:00:00+02:00").unwrap();
        assert_eq!(p.time, Some((12, 0, 0, 0, 120)));
        let p = parse_iso("2024-01-31").unwrap();
        assert!(p.time.is_none());
        assert!(parse_iso("2024-13-01").is_none());
        assert!(parse_iso("nonsense").is_none());
    }
}

/// Civil UTC date/time for Unix seconds (Howard Hinnant's days-from-civil inverse).
fn civil(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y, m, d, (rem / 3600) as u32, (rem % 3600 / 60) as u32, (rem % 60) as u32)
}

/// `YYYYMMDDTHHMMSSZ` for Unix seconds; sortable and safe in file names.
pub fn unix_to_compact(secs: u64) -> String {
    let (y, mo, d, h, mi, s) = civil(secs);
    format!("{y:04}{mo:02}{d:02}T{h:02}{mi:02}{s:02}Z")
}

/// Current UTC time as ISO-8601 (`2024-01-31T12:34:56Z`), computed without the Notes runtime.
pub fn now_iso() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (y, mo, d, h, mi, s) = civil(secs);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

#[cfg(test)]
mod civil_tests {
    #[test]
    fn compact() {
        assert_eq!(super::unix_to_compact(0), "19700101T000000Z");
        assert_eq!(super::unix_to_compact(1_709_210_096), "20240229T123456Z");
    }
}
