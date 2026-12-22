//! When a run is out of time.

/// Parse a timestamp: RFC 3339, or SQLite's `YYYY-MM-DD HH:MM:SS[.f]`
/// (taken as UTC). Used instead of comparing strings: the DB stamps
/// microseconds (`...00.000000Z`) while callers may not (`...00Z`), and `.`
/// sorts before `Z`.
pub(crate) fn parse_time(text: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(text)
        .map(|t| t.with_timezone(&chrono::Utc))
        .ok()
        .or_else(|| {
            chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S%.f")
                .ok()
                .map(|t| t.and_utc())
        })
}
