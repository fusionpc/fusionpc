//! Calendar dates without a time zone, for ages ("this driver is 4 years old").

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;

/// `time` in UTC to the millisecond, as logs write it: `2026-11-06 14:05:09.123Z`.
pub fn utc_stamp(time: SystemTime) -> String {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = since.as_secs();
    let day = Date::from_days(i64::try_from(seconds / 86_400).unwrap_or(i64::MAX));
    let within = seconds % 86_400;
    format!(
        "{day} {:02}:{:02}:{:02}.{:03}Z",
        within / 3600,
        within / 60 % 60,
        within % 60,
        since.subsec_millis()
    )
}

/// The furthest a day count goes either way from 1970 (about 257,000 years, inside the years
/// [`Date::new`] accepts), so no input-derived count can overflow.
const DAY_LIMIT: i64 = 94_000_000;

fn leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn month_days(year: i64, month: u32) -> u32 {
    match month {
        2 if leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct Date {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl Date {
    pub fn new(year: i32, month: u32, day: u32) -> Option<Date> {
        let real = (1..=12).contains(&month)
            && (1..=month_days(i64::from(year), month)).contains(&day)
            && (-262_000..=262_000).contains(&year);
        real.then_some(Date { year, month, day })
    }

    /// `YYYY-MM-DD`, or `YYYYMMDD` (as uninstall entries store it).
    pub fn parse(text: &str) -> Option<Date> {
        let digits: String = text.trim().chars().filter(char::is_ascii_digit).collect();
        let dashed = text.trim().len() == 10 && text.trim().as_bytes().get(4) == Some(&b'-');
        if !(digits.len() == 8 && (dashed || text.trim().len() == 8)) {
            return None;
        }
        Date::new(
            digits[..4].parse().ok()?,
            digits[4..6].parse().ok()?,
            digits[6..8].parse().ok()?,
        )
    }

    pub fn from_system_time(time: SystemTime) -> Date {
        let secs = time
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
        Date::from_days(secs.div_euclid(86_400))
    }

    /// The day `time` falls on in this PC's time zone (what the person calls that day; UTC is
    /// already tomorrow on an American evening).
    pub fn local(time: SystemTime) -> Date {
        let secs = time
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
        Date::from_days(
            secs.saturating_add(fusionpc_win::utc_offset_seconds())
                .div_euclid(86_400),
        )
    }

    /// [`Date::local`] for a time in seconds since 1970.
    pub fn local_seconds(seconds: u64) -> Date {
        Date::local(UNIX_EPOCH + Duration::from_secs(seconds))
    }

    /// Days since 1970-01-01 (negative before it). A date that is not a real day counts as
    /// 1970-01-01. (Howard Hinnant's `days_from_civil`, in 400-year eras.)
    pub fn days(self) -> i64 {
        if Date::new(self.year, self.month, self.day).is_none() {
            return 0;
        }
        let (month, day) = (i64::from(self.month), i64::from(self.day));
        let year = i64::from(self.year) - i64::from(month <= 2);
        let era = year.div_euclid(400);
        let year_of_era = year.rem_euclid(400);
        let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        era * 146_097 + day_of_era - 719_468
    }

    /// The date `days` after 1970-01-01, held to about 257,000 years either way, so no
    /// input-derived count can fail. (Howard Hinnant's `civil_from_days`.)
    pub fn from_days(days: i64) -> Date {
        let shifted = days.clamp(-DAY_LIMIT, DAY_LIMIT) + 719_468;
        let era = shifted.div_euclid(146_097);
        let day_of_era = shifted.rem_euclid(146_097);
        let year_of_era =
            (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let shifted_month = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
        let month = if shifted_month < 10 {
            shifted_month + 3
        } else {
            shifted_month - 9
        };
        let year = year_of_era + era * 400 + i64::from(month <= 2);
        Date {
            year: i32::try_from(year).unwrap_or(0),
            month: u32::try_from(month).unwrap_or(1),
            day: u32::try_from(day).unwrap_or(1),
        }
    }

    /// Whole days from `self` to `later` (negative if `later` is earlier).
    pub fn days_until(self, later: Date) -> i64 {
        later.days() - self.days()
    }

    /// Age in years, with one decimal of precision, as of `now`.
    pub fn years_before(self, now: Date) -> f32 {
        (self.days_until(now) as f32 / 365.25).max(0.0)
    }

    pub fn plus_days(self, days: i64) -> Date {
        Date::from_days(self.days() + days)
    }

    pub fn to_system_time(self) -> SystemTime {
        let days = self.days();
        if days >= 0 {
            UNIX_EPOCH + Duration::from_secs(days as u64 * 86_400)
        } else {
            UNIX_EPOCH
        }
    }
}

impl std::fmt::Display for Date {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

/// A short phrase for an age in days: "today", "3 days ago", "5 months ago", "2 years ago".
pub fn ago(days: i64) -> String {
    let plural = |n: i64, unit: &str| format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
    match days {
        d if d <= 0 => "today".to_string(),
        d if d < 60 => plural(d, "day"),
        d if d < 730 => plural(d / 30, "month"),
        d => plural(d / 365, "year"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_since_the_epoch_match_known_dates() {
        assert_eq!(Date::new(1970, 1, 1).map(Date::days), Some(0));
        assert_eq!(Date::new(2000, 3, 1).map(Date::days), Some(11_017));
        assert_eq!(Date::new(2026, 10, 18).map(Date::days), Some(20_744));
        assert_eq!(Date::new(1969, 12, 31).map(Date::days), Some(-1));
    }

    #[test]
    fn day_counts_match_walking_the_calendar_one_day_at_a_time() {
        // From 1600-01-01 to 2400-12-31, step a day at a time with the month lengths.
        let start = Date::new(1600, 1, 1).expect("date");
        let mut walked = start;
        let mut count = start.days();
        assert_eq!(count, -135_140);
        while walked.year <= 2400 {
            assert_eq!(walked.days(), count, "{walked}");
            assert_eq!(Date::from_days(count), walked, "{count}");
            walked = if walked.day < month_days(i64::from(walked.year), walked.month) {
                Date {
                    day: walked.day + 1,
                    ..walked
                }
            } else if walked.month < 12 {
                Date::new(walked.year, walked.month + 1, 1).expect("date")
            } else {
                Date::new(walked.year + 1, 1, 1).expect("date")
            };
            count += 1;
        }
    }

    #[test]
    fn huge_day_counts_stay_on_real_dates() {
        for days in [i64::MIN, -DAY_LIMIT - 1, DAY_LIMIT + 1, i64::MAX] {
            let date = Date::from_days(days);
            assert!(
                Date::new(date.year, date.month, date.day).is_some(),
                "{date}"
            );
            assert_eq!(Date::from_days(date.days()), date);
        }
    }

    #[test]
    fn log_stamps_are_utc_to_the_millisecond() {
        let time = UNIX_EPOCH + Duration::from_millis(1_793_370_000_125);
        assert_eq!(utc_stamp(time), "2026-10-30 14:20:00.125Z");
        assert_eq!(utc_stamp(UNIX_EPOCH), "1970-01-01 00:00:00.000Z");
    }

    #[test]
    fn days_convert_back_to_the_same_date_for_every_day_in_a_wide_range() {
        for days in (-40_000..60_000).step_by(7) {
            let date = Date::from_days(days);
            assert_eq!(date.days(), days, "{date}");
            assert!(
                Date::new(date.year, date.month, date.day).is_some(),
                "{date}"
            );
        }
    }

    #[test]
    fn dates_parse_in_the_two_shapes_windows_uses_and_reject_nonsense() {
        assert_eq!(Date::parse("2024-05-13"), Date::new(2024, 5, 13));
        assert_eq!(Date::parse("20240513"), Date::new(2024, 5, 13));
        assert_eq!(Date::parse(" 2024-05-13 "), Date::new(2024, 5, 13));
        for bad in [
            "",
            "2024-13-01",
            "2024-02-30",
            "20241301",
            "hello",
            "2024/05/13",
            "2024-5-3",
        ] {
            assert_eq!(Date::parse(bad), None, "{bad}");
        }
        assert_eq!(
            Date::parse("2024-02-29"),
            Date::new(2024, 2, 29),
            "leap day"
        );
        assert_eq!(Date::parse("2023-02-29"), None);
    }

    #[test]
    fn ages_are_counted_in_years_and_never_negative() {
        let now = Date::new(2026, 10, 18).expect("date");
        let old = Date::new(2022, 10, 18).expect("date");
        assert!((old.years_before(now) - 4.0).abs() < 0.01);
        assert_eq!(now.years_before(old), 0.0);
        assert_eq!(old.days_until(now), 1461);
    }

    #[test]
    fn system_time_converts_to_a_date_and_back() {
        let date = Date::new(2025, 6, 1).expect("date");
        assert_eq!(Date::from_system_time(date.to_system_time()), date);
        assert_eq!(date.plus_days(30), Date::new(2025, 7, 1).expect("date"));
    }

    #[test]
    fn ages_read_as_plain_phrases() {
        assert_eq!(ago(0), "today");
        assert_eq!(ago(1), "1 day ago");
        assert_eq!(ago(45), "45 days ago");
        assert_eq!(ago(100), "3 months ago");
        assert_eq!(ago(800), "2 years ago");
    }
}
