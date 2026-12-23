//! Date and time labels. React formats with
//! `Intl.DateTimeFormat` in the UI language; here English uses the en-US
//! shapes and every other language a day-month, 24-hour clock (month and
//! weekday names stay English: chrono ships no locale data without a new
//! feature).

use chrono::{Datelike, NaiveDate, Timelike};

use super::model::local;

fn english() -> bool {
    crate::i18n::language() == "en"
}

fn clock(h: u32, m: u32, two_digit_hour: bool) -> String {
    clock_in(english(), h, m, two_digit_hour)
}

fn clock_in(en: bool, h: u32, m: u32, two_digit_hour: bool) -> String {
    if en {
        let (h12, ampm) = match h {
            0 => (12, "AM"),
            1..=11 => (h, "AM"),
            12 => (12, "PM"),
            _ => (h - 12, "PM"),
        };
        if two_digit_hour {
            format!("{h12:02}:{m:02} {ampm}")
        } else {
            format!("{h12}:{m:02} {ampm}")
        }
    } else {
        format!("{h:02}:{m:02}")
    }
}

/// "9:00 AM" (en) or "09:00".
pub fn time(ms: i64) -> String {
    let d = local(ms);
    clock(d.hour(), d.minute(), false)
}

/// "Mon".
pub fn weekday(day: NaiveDate) -> String {
    day.format("%a").to_string()
}

/// "Mon, Jan 11" (en) or "Mon 11 Jan".
pub fn day(d: NaiveDate) -> String {
    day_in(english(), d)
}

fn day_in(en: bool, day: NaiveDate) -> String {
    if en {
        day.format("%a, %b %-d").to_string()
    } else {
        day.format("%a %-d %b").to_string()
    }
}

/// "Mon, Jan 11, 09:00 AM" (en) or "Mon 11 Jan, 09:00".
pub fn day_time(ms: i64) -> String {
    let d = local(ms);
    format!(
        "{}, {}",
        day(d.date_naive()),
        clock(d.hour(), d.minute(), true)
    )
}

/// "Jan 11 – 17", "Jan 28 – Feb 3" (en) or "11 – 17 Jan" for local days
/// (end inclusive).
pub fn range(first: NaiveDate, last: NaiveDate) -> String {
    range_in(english(), first, last)
}

fn range_in(en: bool, first: NaiveDate, last: NaiveDate) -> String {
    if first == last {
        return day_in(en, first);
    }
    let same_month = first.month() == last.month() && first.year() == last.year();
    match (en, same_month) {
        (true, true) => format!("{} – {}", first.format("%b %-d"), last.day()),
        (true, false) => format!("{} – {}", first.format("%b %-d"), last.format("%b %-d")),
        (false, true) => format!("{} – {}", first.day(), last.format("%-d %b")),
        (false, false) => format!("{} – {}", first.format("%-d %b"), last.format("%-d %b")),
    }
}

/// `toLocaleString(dateStyle: medium, timeStyle: short)`: "Jan 11, 2027, 9:00 AM".
pub fn date_time_medium(ms: i64) -> String {
    let d = local(ms);
    let time = clock(d.hour(), d.minute(), false);
    if english() {
        format!("{} at {time}", d.format("%b %-d, %Y"))
    } else {
        format!("{}, {time}", d.format("%-d %b %Y"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_shapes() {
        // Explicit language: the i18n tests switch the global one.
        let d = NaiveDate::from_ymd_opt(2027, 1, 11).unwrap();
        let ymd = |m, d| NaiveDate::from_ymd_opt(2027, m, d).unwrap();
        assert_eq!(weekday(d), "Mon");
        assert_eq!(day_in(true, d), "Mon, Jan 11");
        assert_eq!(day_in(false, d), "Mon 11 Jan");
        assert_eq!(range_in(true, d, ymd(1, 17)), "Jan 11 – 17");
        assert_eq!(range_in(true, ymd(1, 28), ymd(2, 3)), "Jan 28 – Feb 3");
        assert_eq!(range_in(false, d, ymd(1, 17)), "11 – 17 Jan");
        assert_eq!(clock_in(true, 0, 5, false), "12:05 AM");
        assert_eq!(clock_in(true, 13, 0, true), "01:00 PM");
        assert_eq!(clock_in(false, 9, 0, false), "09:00");
    }
}
