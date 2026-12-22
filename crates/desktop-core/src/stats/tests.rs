//! Tests of the split into days ([ADR 0022] § Tests) and into weeks and months ([ADR 0098]), and of
//! the stats service. Every test names its
//! zone, so none depends on the zone of the machine that runs it. On Windows the zones come from
//! the bundled database, on Linux from the system's.
//!
//! [ADR 0022]: ../../../docs/decisions/0022-time-zones-and-dst-for-stats.md
//! [ADR 0098]: ../../../docs/decisions/0098-stats-over-long-ranges-buckets-and-the-split-per-game.md

use std::str::FromStr;

use jiff::civil::{Date, Weekday};

use super::*;
use crate::Core;
use crate::db::testing::insert_game;
use crate::error::ErrorPayload;
use crate::ids::SessionId;

const MIN: i64 = 60_000;
const H: i64 = 60 * MIN;

/// An instant written with its offset, in epoch milliseconds: unambiguous in any zone.
fn at(text: &str) -> Timestamp {
    jiff::Timestamp::from_str(text)
        .expect("RFC 3339 instant")
        .as_millisecond()
}

/// The milliseconds per day from `from` to `to` in `zone` for the given sessions, through the same
/// pure functions as the service.
fn split_in(zone: &str, from: &str, to: &str, sessions: &[(Timestamp, Timestamp)]) -> Vec<i64> {
    let zone = days::parse_time_zone(zone).expect("zone");
    let from = days::parse_date("from", from).expect("from");
    let to = days::parse_date("to", to).expect("to");
    let (runs, edges) =
        days::buckets(from, to, &zone, StatsUnit::Day, WeekStart::Monday).expect("days");
    let mut totals = vec![0; runs.len()];
    for &(start, end) in sessions {
        days::add_interval(&edges, &mut totals, start, end);
    }
    totals
}

/// The length of each day from `from` to `to` in `zone`.
fn day_lengths(zone: &str, from: &str, to: &str) -> Vec<i64> {
    let zone = days::parse_time_zone(zone).expect("zone");
    let from = days::parse_date("from", from).expect("from");
    let to = days::parse_date("to", to).expect("to");
    let (_, edges) =
        days::buckets(from, to, &zone, StatsUnit::Day, WeekStart::Monday).expect("days");
    edges.windows(2).map(|w| w[1] - w[0]).collect()
}

/// The start of `date` in `zone`.
fn start(zone: &str, date: &str) -> Timestamp {
    let zone = days::parse_time_zone(zone).expect("zone");
    let date = days::parse_date("from", date).expect("date");
    let (_, edges) =
        days::buckets(date, date, &zone, StatsUnit::Day, WeekStart::Monday).expect("day");
    edges[0]
}

/// The buckets of a range in UTC as `from..to` texts.
fn runs(from: &str, to: &str, unit: StatsUnit, week_start: WeekStart) -> Vec<String> {
    let zone = days::parse_time_zone("UTC").expect("zone");
    let from = days::parse_date("from", from).expect("from");
    let to = days::parse_date("to", to).expect("to");
    let (runs, edges) = days::buckets(from, to, &zone, unit, week_start).expect("buckets");
    assert_eq!(edges.len(), runs.len() + 1);
    runs.iter()
        .map(|&(first, last)| format!("{}..{}", days::format_date(first), days::format_date(last)))
        .collect()
}

fn field_of(error: &CoreError) -> Option<&str> {
    match error {
        CoreError::Validation { field, .. } => field.as_deref(),
        _ => None,
    }
}

#[track_caller]
fn assert_invalid(result: CoreResult<impl std::fmt::Debug>, field: &str) {
    let error = result.expect_err("refused");
    assert_eq!(error.code(), "validation.invalid", "{error:?}");
    assert_eq!(field_of(&error), Some(field), "{error:?}");
}

// ---- Day lengths and day starts ----

#[test]
fn berlin_has_a_23_hour_day_in_march_and_a_25_hour_day_in_october() {
    assert_eq!(
        day_lengths("Europe/Berlin", "2025-03-29", "2025-03-31"),
        [24 * H, 23 * H, 24 * H]
    );
    assert_eq!(
        day_lengths("Europe/Berlin", "2025-10-25", "2025-10-27"),
        [24 * H, 25 * H, 24 * H]
    );
    // 01:30 CET to 03:30 CEST is one real hour, across the gap from 02:00 to 03:00.
    let session = (
        at("2025-03-30T01:30:00+01:00"),
        at("2025-03-30T03:30:00+02:00"),
    );
    assert_eq!(
        split_in("Europe/Berlin", "2025-03-30", "2025-03-30", &[session]),
        [H]
    );
    // 02:30 CEST to 02:30 CET is one real hour, inside the repeated hour.
    let session = (
        at("2025-10-26T02:30:00+02:00"),
        at("2025-10-26T02:30:00+01:00"),
    );
    assert_eq!(
        split_in("Europe/Berlin", "2025-10-26", "2025-10-26", &[session]),
        [H]
    );
}

#[test]
fn new_york_has_a_23_hour_day_in_march_and_a_25_hour_day_in_november() {
    assert_eq!(
        day_lengths("America/New_York", "2025-03-08", "2025-03-10"),
        [24 * H, 23 * H, 24 * H]
    );
    assert_eq!(
        day_lengths("America/New_York", "2025-11-01", "2025-11-03"),
        [24 * H, 25 * H, 24 * H]
    );
    assert_eq!(
        start("America/New_York", "2025-03-09"),
        at("2025-03-09T00:00:00-05:00")
    );
    assert_eq!(
        start("America/New_York", "2025-11-03"),
        at("2025-11-03T00:00:00-05:00")
    );
}

#[test]
fn santiago_september_day_has_no_midnight_and_starts_at_one() {
    // On 2025-09-07 the clocks jump from 00:00 to 01:00.
    assert_eq!(
        start("America/Santiago", "2025-09-07"),
        at("2025-09-07T01:00:00-03:00")
    );
    assert_eq!(
        day_lengths("America/Santiago", "2025-09-06", "2025-09-08"),
        [24 * H, 23 * H, 24 * H]
    );
    // 22:00 on the 6th to 03:00 on the 7th is 4 real hours: 2 h, then 01:00 to 03:00.
    let session = (
        at("2025-09-06T22:00:00-04:00"),
        at("2025-09-07T03:00:00-03:00"),
    );
    let split = split_in("America/Santiago", "2025-09-06", "2025-09-07", &[session]);
    assert_eq!(split, [2 * H, 2 * H]);
    assert_eq!(split.iter().sum::<i64>(), session.1 - session.0);
}

#[test]
fn santiago_april_day_before_the_midnight_fold_is_25_hours() {
    // On 2025-04-06 at 00:00 -03 the clocks go back to 23:00 -04 on the 5th.
    assert_eq!(
        day_lengths("America/Santiago", "2025-04-04", "2025-04-06"),
        [24 * H, 25 * H, 24 * H]
    );
    assert_eq!(
        start("America/Santiago", "2025-04-06"),
        at("2025-04-06T00:00:00-04:00")
    );
    // From 23:30 -03 to 00:30 -04: 2 h, both on the 5th, then 30 min on the 6th.
    let session = (
        at("2025-04-05T23:30:00-03:00"),
        at("2025-04-06T00:30:00-04:00"),
    );
    assert_eq!(
        split_in("America/Santiago", "2025-04-05", "2025-04-06", &[session]),
        [3 * H / 2, H / 2]
    );
}

#[test]
fn lord_howe_has_half_hour_changes() {
    assert_eq!(
        day_lengths("Australia/Lord_Howe", "2025-04-05", "2025-04-07"),
        [24 * H, 24 * H + 30 * MIN, 24 * H]
    );
    assert_eq!(
        day_lengths("Australia/Lord_Howe", "2025-10-04", "2025-10-06"),
        [24 * H, 23 * H + 30 * MIN, 24 * H]
    );
}

#[test]
fn utc_days_are_always_24_hours() {
    assert!(
        day_lengths("UTC", "2024-01-01", "2024-12-31")
            .iter()
            .all(|&ms| ms == 24 * H)
    );
}

// ---- The split ----

#[test]
fn session_from_22_to_03_gives_2_and_3_hours() {
    let session = (
        at("2025-06-10T22:00:00+02:00"),
        at("2025-06-11T03:00:00+02:00"),
    );
    assert_eq!(
        split_in("Europe/Berlin", "2025-06-10", "2025-06-11", &[session]),
        [2 * H, 3 * H]
    );
}

#[test]
fn session_across_midnight_and_a_dst_change() {
    // New York, the night of the fall-back: 22:00 EDT to 03:00 EST is 6 real hours.
    let session = (
        at("2025-11-01T22:00:00-04:00"),
        at("2025-11-02T03:00:00-05:00"),
    );
    let split = split_in("America/New_York", "2025-11-01", "2025-11-02", &[session]);
    assert_eq!(split, [2 * H, 4 * H]);
    assert_eq!(split.iter().sum::<i64>(), session.1 - session.0);

    // Berlin, the night of the spring-forward: 23:00 CET to 04:00 CEST is 4 real hours.
    let session = (
        at("2025-03-29T23:00:00+01:00"),
        at("2025-03-30T04:00:00+02:00"),
    );
    let split = split_in("Europe/Berlin", "2025-03-29", "2025-03-30", &[session]);
    assert_eq!(split, [H, 3 * H]);
    assert_eq!(split.iter().sum::<i64>(), session.1 - session.0);
}

#[test]
fn session_of_several_days_fills_each_day_in_between() {
    let session = (
        at("2025-03-28T12:00:00+01:00"),
        at("2025-04-01T12:00:00+02:00"),
    );
    let split = split_in("Europe/Berlin", "2025-03-27", "2025-04-02", &[session]);
    assert_eq!(split, [0, 12 * H, 24 * H, 23 * H, 24 * H, 12 * H, 0]);
    assert_eq!(split.iter().sum::<i64>(), session.1 - session.0);
}

#[test]
fn session_ending_exactly_at_a_day_start_adds_nothing_to_that_day() {
    let session = (
        at("2025-06-10T20:00:00+02:00"),
        at("2025-06-11T00:00:00+02:00"),
    );
    assert_eq!(
        split_in("Europe/Berlin", "2025-06-10", "2025-06-11", &[session]),
        [4 * H, 0]
    );
    // And one that starts exactly at a day start belongs to that day only.
    let session = (
        at("2025-06-11T00:00:00+02:00"),
        at("2025-06-11T01:00:00+02:00"),
    );
    assert_eq!(
        split_in("Europe/Berlin", "2025-06-10", "2025-06-11", &[session]),
        [0, H]
    );
}

#[test]
fn parts_outside_the_range_and_empty_or_reversed_sessions_add_nothing() {
    let sessions = [
        // Starts a year before the range and ends in it.
        (at("2024-06-10T00:00:00Z"), at("2025-06-10T01:00:00Z")),
        // Ends after the range.
        (at("2025-06-11T23:00:00Z"), at("2025-06-12T05:00:00Z")),
        // Empty, reversed, and all before or all after.
        (at("2025-06-10T05:00:00Z"), at("2025-06-10T05:00:00Z")),
        (at("2025-06-10T06:00:00Z"), at("2025-06-10T05:00:00Z")),
        (at("2025-01-01T00:00:00Z"), at("2025-01-01T05:00:00Z")),
        (at("2026-01-01T00:00:00Z"), at("2026-01-01T05:00:00Z")),
        // Far in the future, up to the largest timestamp.
        (i64::MAX - H, i64::MAX),
        (at("2025-06-11T22:00:00Z"), i64::MAX),
        (i64::MIN, at("2025-06-10T00:30:00Z")),
    ];
    assert_eq!(
        split_in("UTC", "2025-06-10", "2025-06-11", &sessions),
        [H + 30 * MIN, 3 * H]
    );
}

#[test]
fn many_overlapping_sessions_sum_exactly() {
    // 1000 sessions of 10 min 0.001 s each, one every 7 min, across a DST night and several
    // midnights (as several games running at once).
    let begin = at("2025-03-29T12:00:00+01:00");
    let sessions: Vec<_> = (0..1000)
        .map(|i| (begin + i * 7 * MIN, begin + i * 7 * MIN + 10 * MIN + 1))
        .collect();
    let split = split_in("Europe/Berlin", "2025-03-28", "2025-04-05", &sessions);
    assert_eq!(split.iter().sum::<i64>(), 1000 * (10 * MIN + 1));
}

// ---- Input checks ----

#[test]
fn bad_dates_are_refused() {
    for bad in [
        "",
        "2025-02-29",
        "2025-13-01",
        "2025-00-10",
        "2025-01-00",
        "2025-01-32",
        "2025-1-01",
        "25-01-01",
        "02025-01-01",
        "+2025-01-01",
        "-2025-01-01",
        "2025-01-01T00:00",
        "2025-01-01Z",
        "2025-01-01+02:00",
        "2025-W01-1",
        "2025-001",
        "2025/01/01",
        " 2025-01-01",
        "2025-01-01 ",
        "2025-01-01\0",
        "\u{ff12}\u{ff10}\u{ff12}\u{ff15}-01-01",
        "2025-0١-01",
    ] {
        assert_invalid(days::parse_date("from", bad), "from");
    }
    assert!(days::parse_date("from", "2024-02-29").is_ok());
    assert!(days::parse_date("from", "0000-01-01").is_ok());
    assert_eq!(
        days::format_date(days::parse_date("from", "0042-03-04").expect("date")),
        "0042-03-04"
    );
}

#[test]
fn bad_zone_names_are_refused() {
    let long = "A".repeat(65);
    let long_valid_looking = format!("Europe/{}", "B".repeat(60));
    for bad in [
        "",
        "EST5EDT,M3.2.0,M11.1.0",
        "CET-1CEST,M3.5.0,M10.5.0/3",
        "+02:00",
        "-05:00",
        "+0200",
        "UTC+2",
        "../../etc/passwd",
        "../etc",
        "Europe/../Europe/Berlin",
        "/etc/localtime",
        "/usr/share/zoneinfo/Europe/Berlin",
        "Europe\\Berlin",
        "C:\\Windows\\System32",
        "Europe/Berlin\0",
        "Europe/Berlin\n",
        "Europe/Berlin\u{7f}",
        "Europe/Berlin ",
        " Europe/Berlin",
        "Europe/Berlín",
        "Europe/Nowhere",
        "Europe/",
        "Etc/Unknown",
        long.as_str(),
        long_valid_looking.as_str(),
    ] {
        assert_invalid(days::parse_time_zone(bad), "time_zone");
    }
    for good in [
        "UTC",
        "Europe/Berlin",
        "europe/berlin",
        "America/Argentina/Buenos_Aires",
        "America/Port-au-Prince",
        "Etc/GMT+2",
    ] {
        assert!(days::parse_time_zone(good).is_ok(), "{good}");
    }
}

#[test]
fn range_checks() {
    let zone = days::parse_time_zone("UTC").expect("zone");
    let date = |text| days::parse_date("from", text).expect("date");
    let buckets =
        |from, to, unit| days::buckets(date(from), date(to), &zone, unit, WeekStart::Monday);

    // 7320 days are allowed, in months. 2020-01-01 + 7319 days is 2040-01-15.
    let (months, _) =
        buckets("2020-01-01", "2040-01-15", StatsUnit::Month).expect("the longest range");
    assert_eq!(months.len(), 241);
    assert_invalid(buckets("2020-01-01", "2040-01-16", StatsUnit::Month), "to");
    assert_invalid(buckets("0000-01-01", "9999-12-31", StatsUnit::Month), "to");
    assert_invalid(buckets("2025-01-02", "2025-01-01", StatsUnit::Day), "from");

    // 400 buckets are allowed, in every unit.
    let (all, _) = buckets("2025-01-01", "2026-02-04", StatsUnit::Day).expect("400 days");
    assert_eq!(all.len(), MAX_BUCKETS);
    assert_invalid(buckets("2025-01-01", "2026-02-05", StatsUnit::Day), "unit");
    // From a Monday to the Sunday 400 weeks later, and one day more.
    let (all, _) = buckets("2020-01-06", "2027-09-05", StatsUnit::Week).expect("400 weeks");
    assert_eq!(all.len(), MAX_BUCKETS);
    assert_invalid(buckets("2020-01-06", "2027-09-06", StatsUnit::Week), "unit");
    assert_invalid(buckets("2020-01-01", "2040-01-15", StatsUnit::Day), "unit");

    // The last date has no next day to end it, in any unit. The day before it has one.
    for unit in [StatsUnit::Day, StatsUnit::Week, StatsUnit::Month] {
        assert_invalid(buckets("9999-12-31", "9999-12-31", unit), "to");
    }
    let (one, _) = buckets("2025-06-10", "2025-06-10", StatsUnit::Day).expect("one");
    assert_eq!(one.len(), 1);
}

// ---- Weeks and months ----

#[test]
fn weeks_start_on_the_asked_day_with_short_ones_at_the_ends() {
    // 2026-12-16 is a Wednesday, 2027-01-05 a Tuesday.
    let weeks = |week_start| runs("2026-12-16", "2027-01-05", StatsUnit::Week, week_start);
    assert_eq!(
        weeks(WeekStart::Monday),
        [
            "2026-12-16..2026-12-20",
            "2026-12-21..2026-12-27",
            "2026-12-28..2027-01-03",
            "2027-01-04..2027-01-05",
        ]
    );
    assert_eq!(
        weeks(WeekStart::Sunday),
        [
            "2026-12-16..2026-12-19",
            "2026-12-20..2026-12-26",
            "2026-12-27..2027-01-02",
            "2027-01-03..2027-01-05",
        ]
    );
    assert_eq!(
        weeks(WeekStart::Saturday),
        [
            "2026-12-16..2026-12-18",
            "2026-12-19..2026-12-25",
            "2026-12-26..2027-01-01",
            "2027-01-02..2027-01-05",
        ]
    );
}

#[test]
fn months_follow_the_calendar_with_short_ones_at_the_ends() {
    assert_eq!(
        runs(
            "2027-12-31",
            "2028-03-01",
            StatsUnit::Month,
            WeekStart::Monday
        ),
        [
            "2027-12-31..2027-12-31",
            "2028-01-01..2028-01-31",
            "2028-02-01..2028-02-29",
            "2028-03-01..2028-03-01",
        ]
    );
}

#[test]
fn a_range_inside_one_week_or_month_is_one_bucket() {
    for unit in [StatsUnit::Week, StatsUnit::Month] {
        assert_eq!(
            runs("2026-12-15", "2026-12-17", unit, WeekStart::Monday),
            ["2026-12-15..2026-12-17"]
        );
    }
}

#[test]
fn weeks_and_months_are_as_long_as_their_days() {
    let zone = days::parse_time_zone("Europe/Berlin").expect("zone");
    let date = |text| days::parse_date("from", text).expect("date");
    let lengths = |from, to, unit| {
        let (_, edges) =
            days::buckets(date(from), date(to), &zone, unit, WeekStart::Monday).expect("buckets");
        edges.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>()
    };
    // The weeks that end with the change days of 2025, and the week after each.
    assert_eq!(
        lengths("2025-03-24", "2025-04-06", StatsUnit::Week),
        [7 * 24 * H - H, 7 * 24 * H]
    );
    assert_eq!(
        lengths("2025-10-20", "2025-11-02", StatsUnit::Week),
        [7 * 24 * H + H, 7 * 24 * H]
    );
    assert_eq!(
        lengths("2025-02-01", "2025-04-30", StatsUnit::Month),
        [28 * 24 * H, 31 * 24 * H - H, 30 * 24 * H]
    );
}

#[test]
fn a_month_that_starts_in_a_midnight_gap_starts_at_its_first_instant() {
    // Paraguay moved its clocks from 00:00 to 01:00 on 2017-10-01, the first of a month and a
    // Sunday.
    let zone = days::parse_time_zone("America/Asuncion").expect("zone");
    let date = |text| days::parse_date("from", text).expect("date");
    for unit in [StatsUnit::Week, StatsUnit::Month] {
        let (_, edges) = days::buckets(
            date("2017-09-28"),
            date("2017-10-03"),
            &zone,
            unit,
            WeekStart::Sunday,
        )
        .expect("buckets");
        assert_eq!(
            edges,
            [
                at("2017-09-28T00:00:00-04:00"),
                at("2017-10-01T01:00:00-03:00"),
                at("2017-10-04T00:00:00-03:00"),
            ]
        );
    }
}

#[test]
fn a_date_that_a_zone_skipped_is_an_empty_day() {
    // Samoa crossed the date line: 2011-12-30 does not exist there.
    assert_eq!(
        day_lengths("Pacific/Apia", "2011-12-29", "2011-12-31"),
        [24 * H, 0, 24 * H]
    );
    let session = (
        at("2011-12-29T22:00:00-10:00"),
        at("2011-12-31T03:00:00+14:00"),
    );
    assert_eq!(
        split_in("Pacific/Apia", "2011-12-29", "2011-12-31", &[session]),
        [2 * H, 0, 3 * H]
    );
}

/// A small pseudo-random generator (xorshift64*), so that the property test needs no crate and
/// gives the same cases on every run.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A number in `0..below`.
    fn below(&mut self, below: i64) -> i64 {
        i64::try_from(self.next() % u64::try_from(below).expect("positive")).expect("small")
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[usize::try_from(self.below(i64::try_from(from.len()).expect("small")))
            .expect("an index")]
    }
}

/// The property of ADR 0098 § 2: whatever the zone, the range, the unit and the week start, a
/// bucket holds what a plain split by day gives for its days, and the buckets cover the range.
#[test]
fn buckets_equal_a_brute_force_split_by_day() {
    const ZONES: [&str; 10] = [
        "UTC",
        "Europe/Berlin",
        "America/New_York",
        "America/Santiago",
        "America/Asuncion",
        "Australia/Lord_Howe",
        "Asia/Kathmandu",
        "Asia/Beirut",
        "Pacific/Apia",
        "Pacific/Auckland",
    ];
    let mut random = Random(0x0098_2026_1222_0001);
    for case in 0..400 {
        let zone_name = random.pick(&ZONES);
        let unit = random.pick(&[StatsUnit::Day, StatsUnit::Week, StatsUnit::Month]);
        let week_start = random.pick(&[WeekStart::Monday, WeekStart::Saturday, WeekStart::Sunday]);
        let longest = if unit == StatsUnit::Day { 400 } else { 900 };
        let length = 1 + random.below(longest);
        let mut from = Date::constant(2010, 1, 1);
        for _ in 0..random.below(5000) {
            from = from.tomorrow().expect("a date");
        }
        // Every day of the range and the day after it, one at a time.
        let mut dates = vec![from];
        for _ in 0..length {
            dates.push(dates[dates.len() - 1].tomorrow().expect("a date"));
        }
        let to = dates[dates.len() - 2];

        let zone = days::parse_time_zone(zone_name).expect("zone");
        let label = format!("case {case}: {zone_name} {from} to {to} {unit:?} {week_start:?}");
        let starts: Vec<Timestamp> = dates
            .iter()
            .map(|date| {
                date.to_zoned_datetime(zone.clone())
                    .expect("a day start")
                    .timestamp()
                    .as_millisecond()
            })
            .collect();
        let (first, last) = (starts[0], starts[starts.len() - 1]);

        // Sessions of up to 3 days, some of them outside the range, and one over everything.
        let mut sessions: Vec<(Timestamp, Timestamp)> = (0..random.below(60))
            .map(|_| {
                let start = first - 4 * 24 * H + random.below(last - first + 8 * 24 * H);
                (start, start + random.below(72 * H))
            })
            .collect();
        if random.below(4) == 0 {
            sessions.push((first - H, last + H));
        }

        let by_day: Vec<i64> = starts
            .windows(2)
            .map(|day| {
                sessions
                    .iter()
                    .map(|&(start, end)| (end.min(day[1]) - start.max(day[0])).max(0))
                    .sum()
            })
            .collect();

        let (runs, edges) = days::buckets(from, to, &zone, unit, week_start)
            .unwrap_or_else(|e| panic!("{label}: {e:?}"));
        let mut totals = vec![0; runs.len()];
        for &(start, end) in &sessions {
            days::add_interval(&edges, &mut totals, start, end);
        }

        let mut day = 0;
        for (index, &(bucket_first, bucket_last)) in runs.iter().enumerate() {
            assert_eq!(bucket_first, dates[day], "{label}: no gap and no overlap");
            // A bucket starts with the range, or where its unit starts.
            let first_of_unit = match (unit, week_start) {
                (StatsUnit::Day, _) => true,
                (StatsUnit::Week, WeekStart::Monday) => bucket_first.weekday() == Weekday::Monday,
                (StatsUnit::Week, WeekStart::Saturday) => {
                    bucket_first.weekday() == Weekday::Saturday
                }
                (StatsUnit::Week, WeekStart::Sunday) => bucket_first.weekday() == Weekday::Sunday,
                (StatsUnit::Month, _) => bucket_first.day() == 1,
            };
            assert!(index == 0 || first_of_unit, "{label}: {bucket_first}");
            let mut brute = 0;
            let mut length = 0;
            while day < dates.len() - 1 && dates[day] <= bucket_last {
                // No other bucket could start inside this one.
                let inside_unit = length == 0
                    || match unit {
                        StatsUnit::Day => false,
                        StatsUnit::Week => length < 7,
                        StatsUnit::Month => dates[day].day() != 1,
                    };
                assert!(inside_unit, "{label}: {bucket_first} is too long");
                brute += by_day[day];
                length += 1;
                day += 1;
            }
            assert_eq!(totals[index], brute, "{label}: {bucket_first}");
        }
        assert_eq!(day, dates.len() - 1, "{label}: the whole range");
    }
}

// ---- The service ----

async fn core() -> Core {
    Core::open_temporary().await.expect("open core")
}

async fn add_session(
    core: &Core,
    game_id: GameId,
    started_at: Timestamp,
    ended_at: Option<Timestamp>,
) {
    sqlx::query(
        "INSERT INTO game_session (id, game_id, local_user_id, started_at, ended_at, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 0)",
    )
    .bind(SessionId::generate())
    .bind(game_id)
    .bind(core.local_user_id())
    .bind(started_at)
    .bind(ended_at)
    .execute(core.pool())
    .await
    .expect("insert session");
}

async fn set_imported(core: &Core, game_id: GameId, seconds: i64) {
    sqlx::query("UPDATE game SET imported_seconds = ?2 WHERE id = ?1")
        .bind(game_id)
        .bind(seconds)
        .execute(core.pool())
        .await
        .expect("set imported_seconds");
}

/// A query by day for every game, with weeks from Monday.
const fn by_day<'a>(from: &'a str, to: &'a str, time_zone: &'a str) -> PlaytimeQuery<'a> {
    PlaytimeQuery {
        from,
        to,
        time_zone,
        unit: StatsUnit::Day,
        week_start: WeekStart::Monday,
        game_id: None,
    }
}

/// The playtime of all games together, per bucket.
fn ms_of(stats: &PlaytimeStats) -> Vec<i64> {
    stats
        .buckets
        .iter()
        .map(|b| b.values.iter().sum::<i64>() + b.other)
        .collect()
}

/// The games of the ranking with their times.
fn ranking_of(stats: &PlaytimeStats) -> Vec<(GameId, i64)> {
    stats.games.iter().map(|g| (g.game_id, g.ms)).collect()
}

#[tokio::test]
async fn playtime_lists_every_bucket_also_with_no_playtime() {
    let core = core().await;
    insert_game(&core, "Never played").await;
    let now = at("2025-06-20T12:00:00Z");
    let stats = core
        .stats()
        .playtime_as_of(by_day("2025-06-10", "2025-06-12", "Europe/Berlin"), now)
        .await
        .expect("playtime");
    let empty = |date: &str| PlaytimeBucket {
        from: date.to_owned(),
        to: date.to_owned(),
        values: Vec::new(),
        other: 0,
    };
    assert_eq!(
        stats,
        PlaytimeStats {
            as_of: now,
            unit: StatsUnit::Day,
            games: Vec::new(),
            other_games: 0,
            buckets: vec![
                empty("2025-06-10"),
                empty("2025-06-11"),
                empty("2025-06-12")
            ],
        }
    );
}

#[tokio::test]
async fn playtime_splits_games_counts_running_sessions_and_skips_imported_seconds() {
    let core = core().await;
    let a = insert_game(&core, "A").await;
    let b = insert_game(&core, "B").await;
    set_imported(&core, a, 100 * 3600).await;
    // A: 22:00 to 03:00 Berlin time.
    add_session(
        &core,
        a,
        at("2025-06-10T22:00:00+02:00"),
        Some(at("2025-06-11T03:00:00+02:00")),
    )
    .await;
    // B: running since 23:00 on the 11th; now is 01:30 on the 12th.
    add_session(&core, b, at("2025-06-11T23:00:00+02:00"), None).await;
    // B: running, but it starts after `now` (a clock that moved back): nothing.
    add_session(&core, b, at("2025-06-12T05:00:00+02:00"), None).await;
    // A: a long tracked session that started weeks before the range (no 7-day bound).
    add_session(
        &core,
        a,
        at("2025-05-01T00:00:00+02:00"),
        Some(at("2025-06-10T01:00:00+02:00")),
    )
    .await;
    // A: far in the future, and long before.
    add_session(&core, a, i64::MAX - H, Some(i64::MAX)).await;
    add_session(&core, a, 0, Some(H)).await;

    let now = at("2025-06-12T01:30:00+02:00");
    let query = by_day("2025-06-10", "2025-06-13", "Europe/Berlin");
    let stats = core
        .stats()
        .playtime_as_of(query, now)
        .await
        .expect("playtime");
    assert_eq!(stats.as_of, now);
    assert_eq!(ranking_of(&stats), [(a, 6 * H), (b, 5 * H / 2)]);
    assert_eq!(stats.other_games, 0);
    let values: Vec<_> = stats.buckets.iter().map(|b| b.values.clone()).collect();
    assert_eq!(values, [[3 * H, 0], [3 * H, H], [0, 3 * H / 2], [0, 0]]);
    assert!(stats.buckets.iter().all(|b| b.other == 0));

    // The game filter: that game only.
    let only_b = PlaytimeQuery {
        game_id: Some(b),
        ..query
    };
    let stats = core
        .stats()
        .playtime_as_of(only_b, now)
        .await
        .expect("playtime of B");
    assert_eq!(ranking_of(&stats), [(b, 5 * H / 2)]);
    assert_eq!(stats.other_games, 0);
    assert_eq!(ms_of(&stats), [0, H, 3 * H / 2, 0]);

    // The same instants in another zone fall on other dates.
    let tokyo = PlaytimeQuery {
        time_zone: "Asia/Tokyo",
        ..only_b
    };
    let stats = core
        .stats()
        .playtime_as_of(tokyo, now)
        .await
        .expect("playtime in Tokyo");
    // 23:00 CEST is 06:00 JST on the 12th; now is 08:30 JST.
    assert_eq!(ms_of(&stats), [0, 0, 5 * H / 2, 0]);
}

#[tokio::test]
async fn playtime_by_week_and_month_puts_a_session_on_both_sides_of_an_edge() {
    let core = core().await;
    let a = insert_game(&core, "A").await;
    // Sunday 31 May 22:00 to Monday 1 June 03:00: the edge of a week and of a month.
    add_session(
        &core,
        a,
        at("2026-05-31T22:00:00+02:00"),
        Some(at("2026-06-01T03:00:00+02:00")),
    )
    .await;
    let now = at("2026-07-01T00:00:00Z");
    for (unit, week_start, wanted) in [
        (
            StatsUnit::Week,
            WeekStart::Monday,
            vec![
                ("2026-05-28", "2026-05-31", 2 * H),
                ("2026-06-01", "2026-06-05", 3 * H),
            ],
        ),
        (
            StatsUnit::Week,
            WeekStart::Sunday,
            vec![
                ("2026-05-28", "2026-05-30", 0),
                ("2026-05-31", "2026-06-05", 5 * H),
            ],
        ),
        (
            StatsUnit::Month,
            WeekStart::Monday,
            vec![
                ("2026-05-28", "2026-05-31", 2 * H),
                ("2026-06-01", "2026-06-05", 3 * H),
            ],
        ),
    ] {
        let stats = core
            .stats()
            .playtime_as_of(
                PlaytimeQuery {
                    unit,
                    week_start,
                    ..by_day("2026-05-28", "2026-06-05", "Europe/Berlin")
                },
                now,
            )
            .await
            .expect("playtime");
        assert_eq!(stats.unit, unit);
        let buckets: Vec<_> = stats
            .buckets
            .iter()
            .map(|b| (b.from.as_str(), b.to.as_str(), b.values[0]))
            .collect();
        assert_eq!(buckets, wanted, "{unit:?} {week_start:?}");
    }
}

#[tokio::test]
async fn the_top_games_are_named_and_the_others_are_one_sum() {
    let core = core().await;
    let day = at("2025-06-10T00:00:00Z");
    let mut games = Vec::new();
    for index in 0..13_i64 {
        let game = insert_game(&core, &format!("Game {index}")).await;
        // The first is played the least: 1, 2, … 13 minutes on the 10th.
        add_session(&core, game, day, Some(day + (index + 1) * MIN)).await;
        games.push(game);
    }
    // On the 11th, only the two least played games of the 10th: one stays among the others.
    add_session(&core, games[0], day + 24 * H, Some(day + 24 * H + MIN)).await;
    add_session(&core, games[1], day + 24 * H, Some(day + 25 * H)).await;
    // A game that was played outside the range only is no other game of it.
    let outside = insert_game(&core, "Outside").await;
    add_session(&core, outside, day - H, Some(day)).await;

    let stats = core
        .stats()
        .playtime_as_of(by_day("2025-06-10", "2025-06-11", "UTC"), day + 48 * H)
        .await
        .expect("playtime");
    // Game 1 leads with 62 minutes, then 13 to 5 minutes. Left out: 2, 3 and 4 minutes.
    let mut wanted = vec![(games[1], 62 * MIN)];
    wanted.extend((4..13).rev().map(|i| (games[i], (i as i64 + 1) * MIN)));
    assert_eq!(ranking_of(&stats), wanted);
    assert_eq!(stats.games.len(), TOP_GAMES);
    assert_eq!(stats.other_games, 3);
    assert_eq!(stats.buckets[0].values[..3], [2 * MIN, 13 * MIN, 12 * MIN]);
    assert_eq!(stats.buckets[0].other, (1 + 3 + 4) * MIN);
    assert_eq!(stats.buckets[1].values[0], H);
    assert_eq!(stats.buckets[1].other, MIN);
    // Nothing is lost: the buckets hold all sessions of the range.
    assert_eq!(
        ms_of(&stats),
        [(1..=13).sum::<i64>() * MIN, 61 * MIN],
        "the named games and the others together"
    );
    for (index, game) in stats.games.iter().enumerate() {
        let sum: i64 = stats.buckets.iter().map(|b| b.values[index]).sum();
        assert_eq!(sum, game.ms, "values are in the order of the games");
    }
}

#[tokio::test]
async fn a_tie_in_the_ranking_goes_to_the_smaller_id() {
    let core = core().await;
    let day = at("2025-06-10T00:00:00Z");
    let mut games = Vec::new();
    for index in 0..12 {
        games.push(insert_game(&core, &format!("Game {index}")).await);
    }
    // Played in the reverse order of the IDs, so the order of the rows cannot decide.
    for (index, &game) in games.iter().rev().enumerate() {
        let start = day + i64::try_from(index).expect("small") * MIN;
        add_session(&core, game, start, Some(start + H)).await;
    }
    games.sort_unstable();
    let stats = core
        .stats()
        .playtime_as_of(by_day("2025-06-10", "2025-06-10", "UTC"), day + 24 * H)
        .await
        .expect("playtime");
    let named: Vec<GameId> = stats.games.iter().map(|g| g.game_id).collect();
    assert_eq!(named, games[..TOP_GAMES]);
    assert_eq!(stats.other_games, 2);
    assert_eq!(stats.buckets[0].other, 2 * H);
}

#[tokio::test]
async fn soft_deleted_games_count_only_with_their_own_filter() {
    let core = core().await;
    let kept = insert_game(&core, "Kept").await;
    let gone = insert_game(&core, "Gone").await;
    let session_at = |hour: i64| at("2025-06-10T00:00:00Z") + hour * H;
    add_session(&core, kept, session_at(1), Some(session_at(2))).await;
    add_session(&core, gone, session_at(3), Some(session_at(6))).await;
    core.games().delete(gone).await.expect("delete");

    let now = at("2025-06-20T00:00:00Z");
    let query = by_day("2025-06-10", "2025-06-10", "UTC");
    let all = core
        .stats()
        .playtime_as_of(query, now)
        .await
        .expect("all games");
    assert_eq!(ranking_of(&all), [(kept, H)]);
    assert_eq!(all.other_games, 0);
    assert_eq!(ms_of(&all), [H]);
    let deleted = core
        .stats()
        .playtime_as_of(
            PlaytimeQuery {
                game_id: Some(gone),
                ..query
            },
            now,
        )
        .await
        .expect("deleted game");
    assert_eq!(ranking_of(&deleted), [(gone, 3 * H)]);
    assert_eq!(ms_of(&deleted), [3 * H]);

    let totals = core.stats().totals().await.expect("totals");
    assert_eq!(totals.games.len(), 1);
    assert_eq!(totals.games[0].game_id, kept);
    assert_eq!(totals.total_seconds, 3600);
}

#[tokio::test]
async fn the_game_of_the_filter_is_in_the_answer_also_when_it_was_not_played() {
    let core = core().await;
    let game = insert_game(&core, "Not played").await;
    let stats = core
        .stats()
        .playtime(PlaytimeQuery {
            game_id: Some(game),
            ..by_day("2025-06-10", "2025-06-11", "UTC")
        })
        .await
        .expect("playtime");
    assert_eq!(ranking_of(&stats), [(game, 0)]);
    assert!(stats.buckets.iter().all(|b| b.values == [0]));
}

#[tokio::test]
async fn playtime_refuses_bad_input() {
    let core = core().await;
    let stats = core.stats();
    let good = by_day("2025-06-10", "2025-06-10", "UTC");
    for (from, to, zone, field) in [
        ("2025-6-10", "2025-06-10", "UTC", "from"),
        ("2025-06-10", "2025-02-30", "UTC", "to"),
        ("2025-06-11", "2025-06-10", "UTC", "from"),
        ("2020-01-01", "2040-01-16", "UTC", "to"),
        ("2025-01-01", "2026-02-05", "UTC", "unit"),
        ("2025-06-10", "2025-06-10", "../../etc/passwd", "time_zone"),
        (
            "2025-06-10",
            "2025-06-10",
            "EST5EDT,M3.2.0,M11.1.0",
            "time_zone",
        ),
    ] {
        assert_invalid(stats.playtime(by_day(from, to, zone)).await, field);
    }
    let error = stats
        .playtime(PlaytimeQuery {
            game_id: Some(GameId::generate()),
            ..good
        })
        .await
        .expect_err("unknown game");
    assert_eq!(error.code(), "game.not_found");

    // The field reaches the UI in the details.
    let error = stats
        .playtime(PlaytimeQuery {
            time_zone: "Europe/Nowhere",
            ..good
        })
        .await
        .expect_err("unknown zone");
    let payload = ErrorPayload::from(error);
    assert_eq!(payload.code, "validation.invalid");
    assert_eq!(
        payload.details,
        Some(serde_json::json!({ "field": "time_zone" }))
    );
}

#[tokio::test]
async fn playtime_with_the_real_clock_reports_its_as_of() {
    let core = core().await;
    let before = db::now();
    let stats = core
        .stats()
        .playtime(by_day("2025-06-10", "2025-06-10", "UTC"))
        .await
        .expect("playtime");
    assert!(stats.as_of >= before && stats.as_of <= db::now());
}

/// ADR 0098 § 5: 20 years with 12 sessions every day (87 840 rows), over 60 games. The limit is
/// far above what a slow CI runner needs in a debug build; a split that walks the days of the range
/// for every session, or a query for each game, does not fit in it.
#[tokio::test]
async fn twenty_years_of_dense_data_take_a_bounded_time() {
    const PER_DAY: i64 = 12;
    const GAMES: i64 = 60;
    let core = core().await;
    for index in 0..GAMES {
        insert_game(&core, &format!("Game {index}")).await;
    }
    let sessions = MAX_DAYS * PER_DAY;
    // In one statement: a round trip for each row would take much longer than the query under test.
    sqlx::query(
        "INSERT INTO game_session (id, game_id, local_user_id, started_at, ended_at, created_at)
         WITH RECURSIVE
             n (i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i + 1 < ?1),
             ranked AS (SELECT id, row_number() OVER (ORDER BY id) - 1 AS place FROM game)
         SELECT randomblob(16), ranked.id, ?2, ?3 + i * 2 * ?4, ?3 + i * 2 * ?4 + ?4, 0
         FROM n JOIN ranked ON ranked.place = n.i % ?5",
    )
    .bind(sessions)
    .bind(core.local_user_id())
    .bind(at("2006-01-01T00:00:00Z"))
    .bind(H)
    .bind(GAMES)
    .execute(core.pool())
    .await
    .expect("insert the sessions");

    let begun = std::time::Instant::now();
    let stats = core
        .stats()
        .playtime(PlaytimeQuery {
            unit: StatsUnit::Month,
            ..by_day("2006-01-01", "2026-01-15", "UTC")
        })
        .await
        .expect("playtime");
    let took = begun.elapsed();
    assert!(took < std::time::Duration::from_secs(10), "{took:?}");
    assert_eq!(stats.buckets.len(), 241);
    assert_eq!(stats.games.len(), TOP_GAMES);
    assert_eq!(stats.other_games, 50);
    assert_eq!(ms_of(&stats).iter().sum::<i64>(), sessions * H);
}

#[tokio::test]
async fn totals_come_from_the_view_with_imported_seconds_and_without_running_sessions() {
    let core = core().await;
    let a = insert_game(&core, "A").await;
    let b = insert_game(&core, "B").await;
    let c = insert_game(&core, "C").await;
    set_imported(&core, a, 1000).await;
    // 1.5 s + 2.5 s: summed in milliseconds first, then truncated once.
    add_session(&core, a, 10_000, Some(11_500)).await;
    add_session(&core, a, 20_000, Some(22_500)).await;
    add_session(&core, a, 30_000, None).await;
    add_session(&core, b, 0, Some(7_200_999)).await;

    let totals = core.stats().totals().await.expect("totals");
    let rows: Vec<_> = totals
        .games
        .iter()
        .map(|g| {
            (
                g.game_id,
                g.total_seconds,
                g.session_seconds,
                g.imported_seconds,
            )
        })
        .collect();
    assert_eq!(rows, [(a, 1004, 4, 1000), (b, 7200, 7200, 0), (c, 0, 0, 0)]);
    assert_eq!(totals.total_seconds, 8204);
    assert_eq!(totals.session_seconds, 7204);
    assert_eq!(totals.imported_seconds, 1000);

    // The chart never shows imported seconds.
    let stats = core
        .stats()
        .playtime_as_of(
            PlaytimeQuery {
                game_id: Some(a),
                ..by_day("1970-01-01", "1970-01-01", "UTC")
            },
            40_000,
        )
        .await
        .expect("playtime");
    assert_eq!(ms_of(&stats), [4_000 + 10_000]);
}

#[tokio::test]
async fn totals_of_an_empty_library() {
    let core = core().await;
    let totals = core.stats().totals().await.expect("totals");
    assert_eq!(
        totals,
        StatsTotals {
            total_seconds: 0,
            session_seconds: 0,
            imported_seconds: 0,
            games: Vec::new(),
        }
    );
}

#[tokio::test]
async fn session_queries_use_a_started_at_index() {
    let core = core().await;
    for sql in [ALL_SESSIONS, GAME_SESSIONS] {
        let plan: Vec<(i64, i64, i64, String)> =
            sqlx::query_as(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
                .fetch_all(core.pool())
                .await
                .expect("query plan");
        let session_step = plan
            .iter()
            .map(|row| row.3.as_str())
            .find(|step| step.contains("game_session"))
            .expect("a step on game_session");
        assert!(
            session_step.contains("game_session_user_started")
                || session_step.contains("game_session_game_started"),
            "{plan:?}"
        );
        assert!(session_step.contains("started_at<?"), "{plan:?}");
    }
}
