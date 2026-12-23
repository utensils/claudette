//! Display formatters, so the same figure reads the same everywhere.

/// Real minus sign (U+2212) for churn and other negative figures.
pub const MINUS: &str = "\u{2212}";

fn compact(value: f64, suffix: &str) -> String {
    let tenths = (value * 10.0).round() / 10.0;
    if tenths.abs() >= 10.0 {
        format!("{}{suffix}", value.round() as i64)
    } else {
        format!("{tenths:.1}{suffix}")
    }
}

/// Counts and token totals: 412, 1.2k, 12k, 1.2M, 12M.
pub fn format_count(n: f64) -> String {
    if !n.is_finite() {
        return "0".into();
    }
    let abs = n.abs();
    if abs < 999.5 {
        format!("{}", n.round() as i64)
    } else if abs < 999_500.0 {
        compact(n / 1000.0, "k")
    } else {
        compact(n / 1_000_000.0, "M")
    }
}

/// `1234567` as `1,234,567`.
pub fn group_digits(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Costs: $0.00, <$0.01, $1.23, $1.2k.
pub fn format_cost(usd: f64) -> String {
    if !usd.is_finite() || usd <= 0.0 {
        return "$0.00".into();
    }
    if usd < 0.01 {
        return "<$0.01".into();
    }
    let rounded = (usd * 100.0).round() / 100.0;
    if rounded < 1000.0 {
        format!("${rounded:.2}")
    } else {
        format!("${:.1}k", usd / 1000.0)
    }
}

/// Churn: "+12" / "−3"; zero carries no sign.
pub fn format_churn(n: f64, added: bool) -> String {
    if !n.is_finite() || n.round() == 0.0 {
        return "0".into();
    }
    let sign = if added { "+" } else { MINUS };
    format!("{sign}{}", format_count(n))
}

/// Parse timestamps from both the SQLite and RFC 3339 writers.
pub fn parse_timestamp(ts: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
    DateTime::parse_from_rfc3339(ts)
        .map(|d| d.with_timezone(&Utc))
        .ok()
        .or_else(|| {
            NaiveDateTime::parse_from_str(ts, "%Y-%m-%d %H:%M:%S")
                .ok()
                .map(|n| Utc.from_utc_datetime(&n))
        })
}

/// A stored UTC timestamp as a short local time: `Dec 19, 15:03`.
/// Unparseable input passes through.
pub fn format_timestamp_short(ts: &str) -> String {
    use chrono::Local;
    match parse_timestamp(ts) {
        Some(d) => d.with_timezone(&Local).format("%b %-d, %H:%M").to_string(),
        None => ts.to_string(),
    }
}

/// `LoadingLabel` elapsed: 5s, 1m 05s.
pub fn format_elapsed(seconds: u64) -> String {
    if seconds < 60 {
        format!("{seconds}s")
    } else {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    }
}

/// Compact elapsed for rows and cards: 45s, 12m, 1h 5m.
pub fn format_elapsed_compact(seconds: u64) -> String {
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return format!("{minutes}m");
    }
    format!("{}h {}m", minutes / 60, minutes % 60)
}

/// Single-line preview of a message body.
pub fn snippet(text: &str, max_chars: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        flat
    } else {
        let mut s: String = flat.chars().take(max_chars.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_timestamps() {
        assert!(format_timestamp_short("2026-12-19 15:03:12").contains(", "));
        assert_eq!(format_timestamp_short("garbage"), "garbage");
    }

    #[test]
    fn counts() {
        assert_eq!(format_count(412.0), "412");
        assert_eq!(format_count(1234.0), "1.2k");
        assert_eq!(format_count(12_345.0), "12k");
        assert_eq!(format_count(999_600.0), "1.0M");
        assert_eq!(format_count(12_400_000.0), "12M");
    }

    #[test]
    fn costs_and_churn() {
        assert_eq!(format_cost(0.0), "$0.00");
        assert_eq!(format_cost(0.004), "<$0.01");
        assert_eq!(format_cost(1.234), "$1.23");
        assert_eq!(format_cost(1234.0), "$1.2k");
        assert_eq!(format_churn(12.0, true), "+12");
        assert_eq!(format_churn(3.0, false), "\u{2212}3");
        assert_eq!(format_churn(0.0, false), "0");
    }

    #[test]
    fn elapsed() {
        assert_eq!(format_elapsed(5), "5s");
        assert_eq!(format_elapsed(65), "1m 05s");
        assert_eq!(format_elapsed_compact(3900), "1h 5m");
        assert_eq!(snippet("a  b\n c", 10), "a b c");
        assert_eq!(snippet("abcdefghijkl", 5), "abcd…");
    }
}
