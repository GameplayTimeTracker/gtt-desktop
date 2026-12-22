//! The pure part of the playtime chart ([ADR 0022], [ADR 0098]): the input checks, the buckets of
//! whole local days with their edges in a time zone, and the split of sessions into the buckets.
//! Nothing here reads the database or the clock.
//!
//! [ADR 0022]: ../../../docs/decisions/0022-time-zones-and-dst-for-stats.md
//! [ADR 0098]: ../../../docs/decisions/0098-stats-over-long-ranges-buckets-and-the-split-per-game.md

use jiff::ToSpan;
use jiff::civil::{Date, Weekday};
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};

use crate::error::{CoreError, CoreResult};
use crate::model::Timestamp;
use crate::settings::WeekStart;

/// The longest range of `stats_playtime` in days, both ends included: 20 years.
pub const MAX_DAYS: i64 = 7320;

/// The most buckets of one answer. A chart with more bars cannot be read, and the cap bounds the
/// answer.
pub const MAX_BUCKETS: usize = 400;

/// How long a bucket of the playtime chart is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum StatsUnit {
    Day,
    Week,
    Month,
}

/// The longest zone name that `stats_playtime` accepts. The longest IANA name is 32 characters.
pub const MAX_ZONE_NAME_LEN: usize = 64;

/// Parses a civil date in the exact form `YYYY-MM-DD`: no time, no offset, no week date, no sign,
/// no other year width. `field` names the input in the error.
pub fn parse_date(field: &str, text: &str) -> CoreResult<Date> {
    let invalid = || CoreError::invalid_field(field, "The date is not a valid YYYY-MM-DD date");
    let bytes = text.as_bytes();
    let shape_ok = bytes.len() == 10
        && bytes.iter().enumerate().all(|(i, &b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        });
    if !shape_ok {
        return Err(invalid());
    }
    // The shape check above makes these parses infallible; the range check is jiff's.
    let number = |range: std::ops::Range<usize>| text[range].parse::<i16>().map_err(|_| invalid());
    let year = number(0..4)?;
    let month = i8::try_from(number(5..7)?).map_err(|_| invalid())?;
    let day = i8::try_from(number(8..10)?).map_err(|_| invalid())?;
    Date::new(year, month, day).map_err(|_| invalid())
}

/// Formats a date as `YYYY-MM-DD`. Only for dates that [`parse_date`] accepts (years 0 to 9999).
#[must_use]
pub fn format_date(date: Date) -> String {
    format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day())
}

/// Checks a zone name from the page and looks it up in the time zone database.
///
/// The character check runs first, so no name that could look like a file path (`..`, a leading
/// `/`, a backslash, a NUL) reaches the lookup. POSIX TZ strings (`EST5EDT,M3.2.0,M11.1.0`) and
/// fixed offsets (`+02:00`) fail it too: they need `,`, `.` or `:`. `UTC` is allowed;
/// `Etc/Unknown`, jiff's marker for an unknown zone, is not.
pub fn parse_time_zone(name: &str) -> CoreResult<TimeZone> {
    let invalid =
        || CoreError::invalid_field("time_zone", "The time zone is not a known IANA name");
    let chars_ok = (1..=MAX_ZONE_NAME_LEN).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-' | b'/'))
        && !name.contains("..")
        && !name.starts_with('/');
    if !chars_ok {
        return Err(invalid());
    }
    let zone = jiff::tz::db().get(name).map_err(|_| invalid())?;
    if zone.is_unknown() {
        return Err(invalid());
    }
    Ok(zone)
}

/// A run of whole local days, both ends included.
pub type DateRun = (Date, Date);

/// The buckets of `from` to `to`, both included, and their edges in `zone`: bucket `i` is
/// `[edges[i], edges[i + 1])`, so `edges.len() == buckets.len() + 1`. A week starts on
/// `week_start`, which the other units do not use. The first and the last bucket are short when the
/// range starts or ends inside a week or a month.
///
/// Only the edges are looked up in the zone, not every day start, and only after the range and the
/// number of buckets passed their checks.
///
/// Fails with `validation.invalid` when `from > to`, when the range is longer than [`MAX_DAYS`],
/// when it has more than [`MAX_BUCKETS`] buckets, or when a day start cannot be computed (a date at
/// the very edge of jiff's range).
pub fn buckets(
    from: Date,
    to: Date,
    zone: &TimeZone,
    unit: StatsUnit,
    week_start: WeekStart,
) -> CoreResult<(Vec<DateRun>, Vec<Timestamp>)> {
    if from > to {
        return Err(CoreError::invalid_field(
            "from",
            "The first date is after the last date",
        ));
    }
    // Civil dates have no zone, so each of these days has exactly 24 h.
    if from.duration_until(to).as_hours() / 24 + 1 > MAX_DAYS {
        return Err(CoreError::invalid_field(
            "to",
            format!("The range is longer than {MAX_DAYS} days"),
        ));
    }
    let out_of_range = |field: &str| CoreError::invalid_field(field, "The date is out of range");

    let mut runs: Vec<DateRun> = Vec::new();
    let mut first = from;
    loop {
        if runs.len() == MAX_BUCKETS {
            return Err(CoreError::invalid_field(
                "unit",
                format!("The range has more than {MAX_BUCKETS} bars. Choose a longer unit"),
            ));
        }
        let last = last_day_of_bucket(first, unit, week_start).min(to);
        runs.push((first, last));
        if last == to {
            break;
        }
        // `last < to`, so the next date exists.
        first = last.tomorrow().map_err(|_| out_of_range("to"))?;
    }

    // The day after the range, before any edge: the last date there is has none.
    let after = to.tomorrow().map_err(|_| out_of_range("to"))?;
    let mut edges = Vec::with_capacity(runs.len() + 1);
    for (index, &(first, _)) in runs.iter().enumerate() {
        let field = if index == 0 { "from" } else { "to" };
        edges.push(start_of(first, zone).ok_or_else(|| out_of_range(field))?);
    }
    edges.push(start_of(after, zone).ok_or_else(|| out_of_range("to"))?);
    Ok((runs, edges))
}

/// The last day of the day, week or month that holds `date`.
fn last_day_of_bucket(date: Date, unit: StatsUnit, week_start: WeekStart) -> Date {
    match unit {
        StatsUnit::Day => date,
        StatsUnit::Week => {
            let first_weekday = match week_start {
                WeekStart::Monday => Weekday::Monday,
                WeekStart::Saturday => Weekday::Saturday,
                WeekStart::Sunday => Weekday::Sunday,
            };
            let days_left = 6 - i64::from(date.weekday().since(first_weekday));
            // Only the last week of the year 9999 ends after the last date there is.
            date.checked_add(days_left.days()).unwrap_or(Date::MAX)
        }
        StatsUnit::Month => date.last_of_month(),
    }
}

/// The first instant whose local date in `zone` is `date`, in epoch milliseconds. jiff's
/// "compatible" rule gives local 00:00, the first instant after a gap at 00:00, or the first of
/// two 00:00s in a fold (ADR 0022 § What a day is).
fn start_of(date: Date, zone: &TimeZone) -> Option<Timestamp> {
    let start = date.to_zoned_datetime(zone.clone()).ok()?;
    Some(start.timestamp().as_millisecond())
}

/// Adds the half-open interval `[start, end)` (epoch milliseconds) to `totals`, one sum for each
/// bucket that `edges` bounds (from [`buckets`]). An empty or reversed interval adds nothing, and so
/// does any part outside the range.
pub fn add_interval(edges: &[Timestamp], totals: &mut [i64], start: Timestamp, end: Timestamp) {
    debug_assert_eq!(edges.len(), totals.len() + 1);
    let (Some(&first), Some(&last)) = (edges.first(), edges.last()) else {
        return;
    };
    let start = start.max(first);
    let end = end.min(last);
    if end <= start {
        return;
    }
    // The last bucket that starts at or before `start`. `start >= first`, so there is one.
    let from = edges.partition_point(|&edge| edge <= start) - 1;
    for (total, edge) in totals.iter_mut().zip(edges.windows(2)).skip(from) {
        if edge[0] >= end {
            break;
        }
        let part = end.min(edge[1]) - start.max(edge[0]);
        if part > 0 {
            *total = total.saturating_add(part);
        }
    }
}
