//! "4m", "2h", "yesterday", "Dec 18": the times the project page shows.

use chrono::{DateTime, Datelike, TimeZone, Utc};

use crate::i18n::{t, tf};

/// How long a review has been running.
pub fn format_running(since_ms: i64, now_ms: i64) -> String {
    let elapsed = (now_ms - since_ms).max(0) / 60_000;
    match elapsed {
        0 => tf("common", "time_ago_minutes", &[("n", &"<1")]),
        1..60 => tf("common", "time_ago_minutes", &[("n", &elapsed)]),
        _ => tf("common", "time_ago_hours", &[("n", &(elapsed / 60))]),
    }
}

/// [`crate::scm_state::time_ago`], but counting seconds under a minute, where
/// its "now" would read as "now ago". Empty for a missing or unreadable time.
pub fn format_age(iso: &str, now: DateTime<Utc>) -> String {
    let Ok(at) = DateTime::parse_from_rfc3339(iso) else {
        return String::new();
    };
    let elapsed = (now - at.with_timezone(&Utc)).num_seconds();
    if elapsed < 60 {
        tf("common", "time_ago_seconds", &[("n", &elapsed.max(0))])
    } else {
        crate::scm_state::time_ago(iso, now)
    }
}

/// A past day: "today", "yesterday" and "3 days ago" within a week, else the
/// date ("Dec 18"). The flag says which of the two it is, which picks the
/// sentence around it.
pub fn format_day<Tz: TimeZone>(at: DateTime<Tz>, now: DateTime<Tz>) -> (bool, String) {
    // By calendar date, so a 23 or 25 hour day still counts as one.
    let days = (now.date_naive() - at.date_naive()).num_days().max(0);
    if days < 7 {
        let text = match days {
            0 => t("common", "day_today").to_string(),
            1 => t("common", "day_yesterday").to_string(),
            2 => t("common", "day_before_yesterday").to_string(),
            n => tf("common", "day_ago", &[("count", &n)]),
        };
        return (true, text);
    }
    let months = t("common", "date_months");
    let month = months
        .split('|')
        .nth(at.month0() as usize)
        .unwrap_or_default();
    let key = if at.year() == now.year() {
        "date_month_day"
    } else {
        "date_month_day_year"
    };
    let text = tf(
        "common",
        key,
        &[("month", &month), ("day", &at.day()), ("year", &at.year())],
    );
    (false, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn running_times() {
        assert_eq!(format_running(0, 30_000), "<1m");
        assert_eq!(format_running(0, 4 * 60_000), "4m");
        assert_eq!(format_running(0, 2 * 3_600_000 + 5), "2h");
        assert_eq!(format_running(10, 0), "<1m");
    }

    #[test]
    fn ages_count_seconds_under_a_minute() {
        let now = at("2026-12-20T12:00:00Z");
        assert_eq!(format_age("2026-12-20T11:59:30Z", now), "30s");
        assert_eq!(format_age("2026-12-20T11:30:00Z", now), "30m");
        assert_eq!(format_age("bogus", now), "");
    }

    #[test]
    fn days_within_a_week_are_relative_then_dates() {
        let now = at("2026-12-20T00:10:00Z");
        let day = |s| format_day(at(s), now);
        assert_eq!(day("2026-12-20T00:00:00Z"), (true, "today".into()));
        assert_eq!(day("2026-12-19T23:59:00Z"), (true, "yesterday".into()));
        assert_eq!(day("2026-12-17T12:00:00Z"), (true, "3 days ago".into()));
        assert_eq!(day("2026-12-13T12:00:00Z"), (false, "Dec 13".into()));
        assert_eq!(day("2025-12-18T12:00:00Z"), (false, "Dec 18, 2025".into()));
        // A time ahead of this clock is today, not the future.
        assert_eq!(day("2026-12-21T12:00:00Z"), (true, "today".into()));
    }
}
