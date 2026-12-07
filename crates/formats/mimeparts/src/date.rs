// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Mail dates: RFC 5322 section 3.3 plus the obsolete forms of section 4.3, read from the
//! raw field value with own code (mail-parser's date parser never runs on a raw field). A
//! date that does not parse keeps its text and gets no instant: a wrong instant is worse
//! than none.

/// A date of a mail header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailDate {
    /// RFC 3339 with the date's own offset (`1997-11-21T09:55:06-06:00`); `-00:00` when the
    /// mail says the offset is unknown (`-0000` or the military zone `Z`, RFC 5322 4.3).
    /// `None` when the date does not parse.
    pub rfc3339: Option<String>,
    /// The instant in seconds since 1970-01-01T00:00:00Z, for ordering; `None` when the date
    /// does not parse.
    pub utc_seconds: Option<i64>,
    /// The date as given.
    pub written: String,
}

/// Parses a mail date. Accepted: an optional day name with its comma, the day, the month
/// name, a year of two, three or four or more digits (two digits under 50 are 20xx, other
/// two- and three-digit years are 1900 plus them), `hh:mm` with optional `:ss`, and a zone:
/// `+hhmm` or `-hhmm` (minutes under 60, hours under 24, so the RFC 3339 offset is valid),
/// `UT`, `UTC`, `GMT`, the US zones `EST` to `PDT`, or `Z`. Comments and folding white space may
/// stand between the tokens. Not accepted, so not guessed: other zone names (`CET` means
/// different offsets to different writers), military letters other than `Z` (RFC 822 gave
/// them the wrong sign, so the offset is not known), a missing zone, a day past the month's
/// end, a time past `23:59:59` other than the leap second `23:59:60`, any text left over, and a year before 1900 or past 9999.
/// The day name is checked to be a day name, not checked against the date.
pub fn parse_date(raw: &str) -> MailDate {
    let parsed = parse_parts(raw);
    MailDate {
        rfc3339: parsed.map(|p| p.rfc3339()),
        utc_seconds: parsed.map(|p| p.utc_seconds()),
        written: raw.to_string(),
    }
}

/// The instant of a date in the RFC 3339 form [`MailDate::rfc3339`] writes
/// (`1997-11-21T09:55:06-06:00`, `-00:00` for an unknown local offset, counted as UTC as
/// [`MailDate::utc_seconds`] counts it), in seconds since 1970-01-01T00:00:00Z. `None` for any
/// other form or a value [`parse_date`] would not give (the same ranges), so a stored date
/// orders as the mail's own date did.
pub fn rfc3339_utc_seconds(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    if b.len() != 25
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || !matches!(b[19], b'+' | b'-')
        || b[22] != b':'
    {
        return None;
    }
    let field = |from: usize, len: usize| number(text.get(from..from + len)?, len, len);
    let (year, month, day) = (field(0, 4)?, field(5, 2)?, field(8, 2)?);
    let (hour, minute, second) = (field(11, 2)?, field(14, 2)?, field(17, 2)?);
    let (zone_hours, zone_minutes) = (field(20, 2)?, field(23, 2)?);
    if zone_hours > 23 || zone_minutes > 59 || !(1..=12).contains(&month) {
        return None;
    }
    let minutes = zone_hours * 60 + zone_minutes;
    let offset = match b[19] {
        b'-' if minutes == 0 => None,
        b'-' => Some(-minutes),
        _ => Some(minutes),
    };
    let valid = (1900..=9999).contains(&year)
        && (1..=days_in_month(year, month)).contains(&day)
        && hour <= 23
        && minute <= 59
        && (second <= 59 || (second == 60 && hour == 23 && minute == 59));
    let parts = Parts {
        year,
        month,
        day,
        hour,
        minute,
        second,
        offset,
    };
    valid.then(|| parts.utc_seconds())
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

#[derive(Clone, Copy)]
struct Parts {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    /// The offset in minutes east of UTC; `None` for `-0000` (unknown local offset).
    offset: Option<i64>,
}

impl Parts {
    fn rfc3339(self) -> String {
        let zone = match self.offset {
            None => "-00:00".to_string(),
            Some(minutes) => {
                let sign = if minutes < 0 { '-' } else { '+' };
                let minutes = minutes.abs();
                format!("{sign}{:02}:{:02}", minutes / 60, minutes % 60)
            }
        };
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{zone}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }

    fn utc_seconds(self) -> i64 {
        let days = days_from_civil(self.year, self.month, self.day);
        days * 86_400 + self.hour * 3_600 + self.minute * 60 + self.second
            - self.offset.unwrap_or(0) * 60
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (the civil-from-days inverse of
/// H. Hinnant's "chrono-compatible low-level date algorithms", written from the formula:
/// eras of 400 years of 146,097 days, the year starting in March so the leap day is last).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let shifted_month = (month + 9) % 12; // March is 0
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    // 719,468 days lie between 0000-03-01 and 1970-01-01.
    era * 146_097 + day_of_era - 719_468
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// The tokens of a date: runs of letters or digits, and the single characters `,` `:` `+`
/// `-`; comments and white space only separate them. `None` for any other character or an
/// unclosed comment.
fn tokens(raw: &str) -> Option<Vec<&str>> {
    let mut out = Vec::new();
    let bytes = raw.as_bytes();
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        match byte {
            b' ' | b'\t' | b'\r' | b'\n' => at += 1,
            b'(' => at = crate::addr::skip_comment(bytes, at)?,
            b',' | b':' | b'+' | b'-' => {
                out.push(raw.get(at..=at)?);
                at += 1;
            }
            _ if byte.is_ascii_alphanumeric() => {
                let alpha = byte.is_ascii_alphabetic();
                let end = bytes
                    .get(at..)?
                    .iter()
                    .position(|b| {
                        if alpha {
                            !b.is_ascii_alphabetic()
                        } else {
                            !b.is_ascii_digit()
                        }
                    })
                    .map_or(bytes.len(), |n| at + n);
                out.push(raw.get(at..end)?);
                at = end;
            }
            _ => return None,
        }
    }
    Some(out)
}

fn number(token: &str, min_len: usize, max_len: usize) -> Option<i64> {
    if token.len() < min_len || token.len() > max_len || !token.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    token.parse().ok()
}

fn parse_parts(raw: &str) -> Option<Parts> {
    let tokens = tokens(raw)?;
    let mut rest = tokens.as_slice();
    // Optional day name and comma.
    if let [name, ",", tail @ ..] = rest {
        if !DAYS.iter().any(|d| d.eq_ignore_ascii_case(name)) {
            return None;
        }
        rest = tail;
    }
    let [day, month, year, hour, ":", minute, tail @ ..] = rest else {
        return None;
    };
    let day = number(day, 1, 2)?;
    let month = MONTHS
        .iter()
        .position(|m| m.eq_ignore_ascii_case(month))
        .and_then(|i| i64::try_from(i + 1).ok())?;
    let year = match number(year, 2, 4)? {
        y if year.len() == 2 && y < 50 => 2000 + y,
        y if year.len() <= 3 => 1900 + y,
        y => y,
    };
    let hour = number(hour, 2, 2)?;
    let minute = number(minute, 2, 2)?;
    let (second, zone) = match tail {
        [":", second, zone @ ..] => (number(second, 2, 2)?, zone),
        zone => (0, zone),
    };
    let offset = zone_offset(zone)?;
    let valid = (1900..=9999).contains(&year)
        && (1..=days_in_month(year, month)).contains(&day)
        && hour <= 23
        && minute <= 59
        // A leap second (`:60`) is inserted only after 23:59:59; at any other minute it is
        // not a time.
        && (second <= 59 || (second == 60 && hour == 23 && minute == 59));
    valid.then_some(Parts {
        year,
        month,
        day,
        hour,
        minute,
        second,
        offset,
    })
}

/// The zone of the date as minutes east of UTC (`Some(None)` for an unknown local offset);
/// `None` when the zone is missing, unknown or followed by more tokens.
fn zone_offset(zone: &[&str]) -> Option<Option<i64>> {
    match zone {
        [sign @ ("+" | "-"), digits] => {
            let value = number(digits, 4, 4)?;
            let (hours, minutes) = (value / 100, value % 100);
            if hours > 23 || minutes > 59 {
                return None;
            }
            let minutes = hours * 60 + minutes;
            Some(match *sign {
                "-" if minutes == 0 => None,
                "-" => Some(-minutes),
                _ => Some(minutes),
            })
        }
        [name] => {
            let hours = match name.to_ascii_uppercase().as_str() {
                // `UTC` is not in RFC 5322, but it has one meaning and generated mail
                // writes it.
                "UT" | "UTC" | "GMT" => 0,
                "Z" => return Some(None),
                "EDT" => -4,
                "EST" | "CDT" => -5,
                "CST" | "MDT" => -6,
                "MST" | "PDT" => -7,
                "PST" => -8,
                _ => return None,
            };
            Some(Some(hours * 60))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{days_from_civil, parse_date, rfc3339_utc_seconds};

    #[test]
    fn rfc3339_gives_back_the_instant_of_the_date() {
        for raw in [
            "Fri, 21 Nov 1997 09:55:06 -0600",
            "Mon, 1 Jan 2024 10:00:00 +0200",
            "1 Jan 2024 09:30 +0000",
            "Thu, 13 Feb 1969 23:32:54 -0330",
            "Sat, 31 Dec 2016 23:59:60 +0000",
            "Tue, 1 Jul 2003 10:52:37 -0000",
            "29 Feb 2000 00:00 Z",
        ] {
            let d = parse_date(raw);
            let rfc = d.rfc3339.as_deref().unwrap();
            assert_eq!(rfc3339_utc_seconds(rfc), d.utc_seconds, "{raw} {rfc}");
        }
        // Offsets move the instant: 10:00 at +02:00 is before 09:30 at +00:00.
        let a = rfc3339_utc_seconds("2024-01-01T10:00:00+02:00").unwrap();
        let b = rfc3339_utc_seconds("2024-01-01T09:30:00+00:00").unwrap();
        assert!(a < b);
        assert_eq!(a, 1_704_096_000);
    }

    #[test]
    fn rfc3339_refuses_other_forms_and_ranges() {
        for bad in [
            "",
            "2024-01-01",
            "2024-01-01T10:00:00Z",
            "2024-01-01T10:00:00+0200",
            "2024-01-01 10:00:00+02:00",
            "2024-13-01T10:00:00+02:00",
            "2023-02-29T10:00:00+02:00",
            "2024-01-01T24:00:00+02:00",
            "2024-01-01T10:60:00+02:00",
            "2024-01-01T10:00:60+02:00",
            "2024-01-01T10:00:00+24:00",
            "2024-01-01T10:00:00+02:60",
            "1899-12-31T10:00:00+02:00",
            "2024-01-01T10:00:00+02:00 ",
            "+024-01-01T10:00:00+02:00",
            "2024-01-01T10:00:0\u{e9}02:00",
        ] {
            assert_eq!(rfc3339_utc_seconds(bad), None, "{bad}");
        }
    }

    #[test]
    fn civil_days_match_known_dates() {
        // Values from Python's `datetime.date.toordinal() - 719163`.
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(days_from_civil(1900, 3, 1), -25_508);
        assert_eq!(days_from_civil(9999, 12, 31), 2_932_896);
    }
}
