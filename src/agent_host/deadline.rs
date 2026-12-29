//! When a run is out of time.

use chrono::{DateTime, Duration, Utc};

/// Where a stored deadline stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeadlineState {
    /// The run has no deadline.
    None,
    /// Not reached yet; the deadline's own instant still counts as in time.
    Ahead,
    /// Past: settle the run as timed out and stop its agent.
    Passed,
    /// The stored text is not a time. Never treated as passed; the caller
    /// logs it.
    Unreadable,
}

/// Where the deadline `deadline_at` stands at `now`.
pub fn deadline_state(deadline_at: Option<&str>, now: DateTime<Utc>) -> DeadlineState {
    let Some(deadline) = deadline_at else {
        return DeadlineState::None;
    };
    match parse_time(deadline) {
        Some(t) if t < now => DeadlineState::Passed,
        Some(_) => DeadlineState::Ahead,
        None => DeadlineState::Unreadable,
    }
}

/// `now` plus the timeout, RFC 3339; `None` without a timeout.
pub fn deadline_after(timeout_minutes: Option<u32>, now: DateTime<Utc>) -> Option<String> {
    timeout_minutes.map(|m| (now + Duration::minutes(i64::from(m))).to_rfc3339())
}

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
