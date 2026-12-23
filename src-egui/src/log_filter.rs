//! Early diagnostics initialization, before database migrations and worker startup.
use std::sync::atomic::{AtomicU8, Ordering};
use std::{path::Path, time::Duration};

use rusqlite::{Connection, OpenFlags};

pub const LOG_LEVEL_KEY: &str = "diagnostics.log_level";
pub const VERBOSITY_KEY: &str = "diagnostics.frontend_verbosity";

/// A first launch, a schema upgrade in progress, or a busy database should
/// use the default filter without creating a database or delaying the window.
fn persisted(db: &Path) -> Option<String> {
    stored(db, LOG_LEVEL_KEY)
}

fn stored(db: &Path, key: &str) -> Option<String> {
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    conn.busy_timeout(Duration::ZERO).ok()?;
    conn.query_row(
        "SELECT value FROM app_settings WHERE key = ?1",
        [key],
        |row| row.get::<_, String>(0),
    )
    .ok()
    .filter(|level| !level.trim().is_empty())
}

/// "Frontend log verbosity" (`diagnostics.frontend_verbosity`): how much the
/// interface's own modules write. Errors always; warnings from "warnings";
/// info with "all". Debug and trace are left to the log filter, as the
/// reference's `log.debug` was.
static UI_VERBOSITY: AtomicU8 = AtomicU8::new(0);

pub fn set_ui_verbosity(value: Option<&str>) {
    let level = match value {
        Some("warnings") => 1,
        Some("all") => 2,
        _ => 0,
    };
    UI_VERBOSITY.store(level, Ordering::Relaxed);
}

/// Whether `module` is part of the interface rather than the backend, the OS
/// integration or startup.
fn is_ui(module: &str) -> bool {
    let Some(rest) = module.strip_prefix("claudette_egui::") else {
        return false;
    };
    let top = rest.split("::").next().unwrap_or(rest);
    !matches!(
        top,
        "backend" | "os" | "debug_server" | "log_filter" | "repaint"
    )
}

fn allowed(module: Option<&str>, level: tracing::Level, verbosity: u8) -> bool {
    if !module.is_some_and(is_ui) {
        return true;
    }
    match level {
        tracing::Level::WARN => verbosity >= 1,
        tracing::Level::INFO => verbosity >= 2,
        _ => true,
    }
}

fn gate(meta: &tracing::Metadata<'_>) -> bool {
    let verbosity = UI_VERBOSITY.load(Ordering::Relaxed);
    allowed(meta.module_path(), *meta.level(), verbosity)
}

pub fn init(db: &Path) -> Option<claudette::logging::LogHandle> {
    set_ui_verbosity(stored(db, VERBOSITY_KEY).as_deref());
    claudette::logging::set_event_gate(gate);
    let handle = claudette::logging::init_with_override(persisted(db).as_deref());
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!(
            target: "claudette::panic",
            thread = std::thread::current().name().unwrap_or("unnamed"),
            panic = %info,
            backtrace = %std::backtrace::Backtrace::force_capture(),
            "thread panicked"
        );
        previous(info);
    }));
    handle
}

pub fn validate_env_filter(spec: &str) -> Result<(), String> {
    tracing_subscriber::EnvFilter::try_new(spec)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Retain the old target-only grammar as a compatibility check for simple filters.
    fn parse_targets(spec: &str) -> Result<tracing_subscriber::filter::Targets, String> {
        validate_env_filter(spec.trim())?;
        spec.trim()
            .parse::<tracing_subscriber::filter::Targets>()
            .map_err(|e| e.to_string())
    }

    #[test]
    fn verbosity_gates_only_the_interfaces_warnings_and_info() {
        use tracing::Level;
        let ui = Some("claudette_egui::views::chat");
        for (verbosity, warn, info) in [(0, false, false), (1, true, false), (2, true, true)] {
            assert!(allowed(ui, Level::ERROR, verbosity));
            assert_eq!(allowed(ui, Level::WARN, verbosity), warn);
            assert_eq!(allowed(ui, Level::INFO, verbosity), info);
            assert!(allowed(ui, Level::DEBUG, verbosity));
        }
        for other in [
            Some("claudette_egui"),
            Some("claudette_egui::backend::turn"),
            Some("claudette_egui::os::ipc"),
            Some("claudette::db"),
            None,
        ] {
            assert!(allowed(other, Level::INFO, 0), "{other:?}");
        }
    }

    #[test]
    fn startup_read_skips_missing_or_incomplete_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        assert_eq!(persisted(&path), None);
        assert!(!path.exists());
        std::fs::write(&path, b"corrupt").unwrap();
        assert_eq!(persisted(&path), None);
        assert_eq!(std::fs::read(path).unwrap(), b"corrupt");
    }

    #[test]
    fn startup_read_respects_saved_level_reset_and_exclusive_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE app_settings(key TEXT PRIMARY KEY, value TEXT);")
            .unwrap();
        assert_eq!(persisted(&path), None);
        for (stored, expected) in [
            ("warn", Some("warn")),
            ("claudette=trace", Some("claudette=trace")),
            (" ", None),
            ("", None),
        ] {
            conn.execute(
                "INSERT OR REPLACE INTO app_settings VALUES ('diagnostics.log_level',?1)",
                [stored],
            )
            .unwrap();
            assert_eq!(persisted(&path).as_deref(), expected);
        }
        conn.execute_batch("UPDATE app_settings SET value='debug'; BEGIN EXCLUSIVE;")
            .unwrap();
        let start = std::time::Instant::now();
        assert_eq!(persisted(&path), None);
        assert!(start.elapsed() < Duration::from_secs(1));
        conn.execute_batch("ROLLBACK").unwrap();
        assert_eq!(persisted(&path).as_deref(), Some("debug"));
    }

    /// Inputs covering every parser state; each must get the same verdict
    /// (and message) as `EnvFilter::try_new`.
    const CORPUS: &[&str] = &[
        "",
        ",",
        "info",
        "INFO",
        "Warn",
        "off",
        "0",
        "5",
        "6",
        "trace,debug",
        "claudette=debug",
        "claudette=debug,info",
        "claudette::chat=trace,warn",
        "claudette=",
        "claudette=nope",
        "claudette=6",
        "my-crate_x=info",
        "claudette[span]=debug",
        "[span]=debug",
        "[span]",
        "[{field}]=info",
        "[span{field=1}]=info",
        "[span{field=(}]=info",
        "[span{a=1,b=true}]",
        "[span{}]=info",
        "[span{a,}]",
        "[span{a=\"x\"}]=warn",
        "target[span{field=value}]=trace",
        "[span",
        "[span{field",
        "[span{field}",
        "[span]x",
        "[span]]",
        "=info",
        "!bad",
        " info ",
        " ",
        "info, ",
        "info, claudette=debug",
        " a=info",
        " [s{f}]",
        "info,,warn",
        "a=b=c",
        "a b",
        "claudette=debug,[x]",
        "café=info",
        "a[b]=",
        "a[b]=x,c",
    ];

    #[test]
    fn validator_agrees_with_env_filter() {
        for spec in CORPUS {
            let ours = validate_env_filter(spec);
            let real = tracing_subscriber::EnvFilter::try_new(spec)
                .map(|_| ())
                .map_err(|e| e.to_string());
            assert_eq!(ours, real, "{spec:?}");
        }
    }

    #[test]
    fn rust_log_targets_parse_common_specs() {
        assert!(parse_targets("info").is_ok());
        assert!(parse_targets("claudette=debug,warn").is_ok());
        assert!(parse_targets(" claudette::egui=trace ").is_ok());
        assert!(parse_targets("claudette=nope").is_err());
        let t = parse_targets("claudette=debug,warn").unwrap();
        assert!(t.would_enable("claudette::chat", &tracing::Level::DEBUG));
        assert!(!t.would_enable("hyper", &tracing::Level::INFO));
    }
}
