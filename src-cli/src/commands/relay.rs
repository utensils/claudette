//! `claudette relay …`: the relay as this machine sees it.
//!
//! `relay stats` prints the path counters (#1130): which path relayed
//! sessions ran on (the relay pipe, direct, iroh), for how long, the
//! bytes they carried, and how direct upgrades went. The counters are
//! kept on this machine only; the app answers this over the local socket
//! and never to a paired or relayed device.

use std::error::Error;

use clap::Subcommand;
use serde_json::{Value, json};

use crate::ipc::CallError;
use crate::{discovery, ipc, output};

/// The IPC method (local CLI only).
const STATS_METHOD: &str = "relay.stats";

#[derive(Subcommand)]
pub enum Action {
    /// Show which path relayed sessions ran on (relay pipe, direct, iroh),
    /// for how long, the bytes they carried, and how direct upgrades
    /// went. Counted on this machine only. Pair with `--json` for
    /// scripting.
    Stats,
}

pub async fn run(action: Action, json: bool) -> Result<(), Box<dyn Error>> {
    let info = discovery::read_app_info()?;
    match action {
        Action::Stats => {
            let value = ipc::call(&info, STATS_METHOD, json!({}))
                .await
                .map_err(explain)?;
            if json {
                output::print_json(&value)?;
            } else {
                print!("{}", render_stats(&value));
            }
        }
    }
    Ok(())
}

/// An app older than this CLI does not know the method.
fn explain(e: CallError) -> Box<dyn Error> {
    match e {
        CallError::Server(err) if err.message == format!("Unknown method: {STATS_METHOD}") => {
            "the running Claudette app has no relay stats; update the desktop app to use \
             `claudette relay stats`"
                .into()
        }
        other => Box::new(other),
    }
}

fn u(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}

/// `1.5 MB`, `512 B` (powers of 1000, as the app shows them).
pub(crate) fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["kB", "MB", "GB", "TB", "PB"];
    if n < 1000 {
        return format!("{n} B");
    }
    let mut v = n as f64 / 1000.0;
    let mut unit = 0;
    while v >= 1000.0 && unit < UNITS.len() - 1 {
        v /= 1000.0;
        unit += 1;
    }
    format!("{v:.1} {}", UNITS[unit])
}

/// `2d 3h`, `4h 05m`, `3m 07s`, `12s`.
pub(crate) fn human_duration(ms: u64) -> String {
    let s = ms / 1000;
    let (d, h, m, sec) = (s / 86_400, (s / 3600) % 24, (s / 60) % 60, s % 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m {sec:02}s")
    } else {
        format!("{sec}s")
    }
}

/// `YYYY-MM-DD` (UTC) of a Unix time in ms.
pub(crate) fn utc_date(ms: u64) -> String {
    // Howard Hinnant's civil-from-days.
    let z = (ms / 86_400_000) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// The human-readable report.
pub(crate) fn render_stats(v: &Value) -> String {
    let mut out = String::new();
    let retention = v.get("retention").cloned().unwrap_or(Value::Null);
    out.push_str(&format!(
        "Relay connections counted on this machine (kept {} days, at most {} sessions).\n",
        u(&retention, "days"),
        u(&retention, "max_sessions"),
    ));
    let sessions = u(v, "sessions");
    if sessions == 0 {
        out.push_str("No relayed sessions yet.\n");
        return out;
    }
    let since = v
        .get("since_ms")
        .and_then(Value::as_u64)
        .map(|ms| format!("Since {}: ", utc_date(ms)))
        .unwrap_or_default();
    out.push_str(&format!(
        "{since}{sessions} session{} ({} served here, {} to other devices).\n\n",
        if sessions == 1 { "" } else { "s" },
        u(v, "host_sessions"),
        u(v, "guest_sessions"),
    ));
    out.push_str(&format!(
        "{:<8}  {:>8}  {:>9}  {:>10}  {:>10}\n",
        "PATH", "SESSIONS", "TIME", "RECEIVED", "SENT"
    ));
    for p in v
        .get("paths")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = p.get("path").and_then(Value::as_str).unwrap_or("?");
        let label = if name == "iroh" { "iroh*" } else { name };
        out.push_str(&format!(
            "{:<8}  {:>8}  {:>9}  {:>10}  {:>10}\n",
            label,
            u(p, "sessions"),
            human_duration(u(p, "duration_ms")),
            human_bytes(u(p, "bytes_in")),
            human_bytes(u(p, "bytes_out")),
        ));
    }
    let up = v.get("upgrades").cloned().unwrap_or(Value::Null);
    out.push_str(&format!(
        "\nDirect upgrades: {} offered, {} tried, {} succeeded, {} failed; {} fell back to the relay.\n",
        u(&up, "offers"),
        u(&up, "attempts"),
        u(&up, "succeeded"),
        u(&up, "failed"),
        u(&up, "fallbacks"),
    ));
    out.push_str("* iroh is not available yet.\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Value {
        json!({
            "retention": {"days": 90, "max_sessions": 5000},
            "since_ms": 1_765_324_800_000u64, // 2025-12-10
            "sessions": 3,
            "host_sessions": 2,
            "guest_sessions": 1,
            "paths": [
                {"path": "pipe", "sessions": 3, "duration_ms": 125_000, "bytes_in": 2_500, "bytes_out": 999},
                {"path": "direct", "sessions": 2, "duration_ms": 7_380_000, "bytes_in": 3_400_000, "bytes_out": 12_000},
                {"path": "iroh", "sessions": 0, "duration_ms": 0, "bytes_in": 0, "bytes_out": 0}
            ],
            "upgrades": {"offers": 3, "attempts": 3, "succeeded": 2, "failed": 1, "fallbacks": 1}
        })
    }

    #[test]
    fn the_report_shows_every_path_and_the_upgrades() {
        let text = render_stats(&sample());
        let expected = "\
Relay connections counted on this machine (kept 90 days, at most 5000 sessions).
Since 2025-12-10: 3 sessions (2 served here, 1 to other devices).

PATH      SESSIONS       TIME    RECEIVED        SENT
pipe             3     2m 05s      2.5 kB       999 B
direct           2     2h 03m      3.4 MB     12.0 kB
iroh*            0         0s         0 B         0 B

Direct upgrades: 3 offered, 3 tried, 2 succeeded, 1 failed; 1 fell back to the relay.
* iroh is not available yet.
";
        assert_eq!(text, expected);
    }

    #[test]
    fn an_empty_machine_says_so() {
        let text = render_stats(&json!({
            "retention": {"days": 90, "max_sessions": 5000},
            "since_ms": null,
            "sessions": 0,
            "paths": [],
            "upgrades": {}
        }));
        assert_eq!(
            text,
            "Relay connections counted on this machine (kept 90 days, at most 5000 sessions).\n\
             No relayed sessions yet.\n"
        );
    }

    #[test]
    fn units() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(999), "999 B");
        assert_eq!(human_bytes(1_000), "1.0 kB");
        assert_eq!(human_bytes(1_234_567_890), "1.2 GB");
        assert_eq!(human_duration(59_999), "59s");
        assert_eq!(human_duration(3_600_000), "1h 00m");
        assert_eq!(human_duration(2 * 86_400_000 + 3 * 3_600_000), "2d 3h");
        assert_eq!(utc_date(0), "1970-01-01");
        assert_eq!(utc_date(951_782_400_000), "2000-02-29");
    }

    /// An app older than this CLI gets a clear message, not "Unknown
    /// method"; other errors pass through.
    #[test]
    fn an_older_app_is_explained() {
        let old = CallError::Server(claudette::rpc::RpcError {
            code: -32601,
            message: "Unknown method: relay.stats".into(),
            data: None,
        });
        assert!(explain(old).to_string().contains("update the desktop app"));
        let other = CallError::Server(claudette::rpc::RpcError {
            code: -1,
            message: "database is locked".into(),
            data: None,
        });
        assert_eq!(explain(other).to_string(), "database is locked");
    }
}
