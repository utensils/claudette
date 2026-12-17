//! Auto-sleep and scheduled-wake settings, read from `app_settings` with
//! their defaults.
//!
//! Values are stored as strings like every other app setting: booleans as
//! `"true"` / `"false"`, numbers as decimal minutes. A missing or unreadable
//! value falls back to the default, so a bad write can't switch a feature
//! on or off by accident.

use crate::db::Database;

/// `"true"` turns on sleeping idle workspaces. Default off.
pub const AUTO_SLEEP_ENABLED_KEY: &str = "auto_sleep_enabled";
/// Minutes a workspace must be idle before the sweep sleeps it.
pub const AUTO_SLEEP_IDLE_MINUTES_KEY: &str = "auto_sleep_idle_minutes";
/// `"true"`: sleep only idle workspaces that are waiting on a schedule.
pub const AUTO_SLEEP_ONLY_WHEN_WAITING_KEY: &str = "auto_sleep_only_when_waiting";
/// Minutes before a scheduled run to wake its sleeping workspace.
pub const AUTO_SLEEP_WAKE_EARLY_MINUTES_KEY: &str = "auto_sleep_wake_early_minutes";
/// `"true"`: a workspace woken for a run goes back to sleep afterwards.
pub const AUTO_SLEEP_RETURN_AFTER_RUN_KEY: &str = "auto_sleep_return_after_run";

pub const DEFAULT_IDLE_MINUTES: u32 = 30;
/// Floor and ceiling for the idle time. Zero would sleep a workspace the
/// moment it goes idle; a day is far past any useful idle window.
pub const MIN_IDLE_MINUTES: u32 = 1;
pub const MAX_IDLE_MINUTES: u32 = 24 * 60;
pub const DEFAULT_WAKE_EARLY_MINUTES: u32 = 2;
pub const MAX_WAKE_EARLY_MINUTES: u32 = 5;

/// The stored settings, with defaults applied and numbers clamped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepSettings {
    pub auto_sleep_enabled: bool,
    pub idle_minutes: u32,
    pub only_when_waiting: bool,
    pub wake_early_minutes: u32,
    pub return_after_run: bool,
}

impl Default for SleepSettings {
    fn default() -> Self {
        Self {
            auto_sleep_enabled: false,
            idle_minutes: DEFAULT_IDLE_MINUTES,
            only_when_waiting: true,
            wake_early_minutes: DEFAULT_WAKE_EARLY_MINUTES,
            return_after_run: true,
        }
    }
}

impl SleepSettings {
    /// Read from `app_settings`. A read error logs and yields the defaults.
    pub fn load(db: &Database) -> Self {
        Self::from_lookup(|key| match db.get_app_setting(key) {
            Ok(value) => value,
            Err(e) => {
                tracing::warn!(
                    target: "claudette::workspace",
                    key,
                    error = %e,
                    "failed to read sleep setting; using its default"
                );
                None
            }
        })
    }

    /// Build from any key lookup (the stored string per key, `None` when
    /// unset).
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Self {
        let d = Self::default();
        Self {
            auto_sleep_enabled: parse_bool(get(AUTO_SLEEP_ENABLED_KEY), d.auto_sleep_enabled),
            idle_minutes: parse_minutes(
                get(AUTO_SLEEP_IDLE_MINUTES_KEY),
                d.idle_minutes,
                MIN_IDLE_MINUTES,
                MAX_IDLE_MINUTES,
            ),
            only_when_waiting: parse_bool(
                get(AUTO_SLEEP_ONLY_WHEN_WAITING_KEY),
                d.only_when_waiting,
            ),
            wake_early_minutes: parse_minutes(
                get(AUTO_SLEEP_WAKE_EARLY_MINUTES_KEY),
                d.wake_early_minutes,
                0,
                MAX_WAKE_EARLY_MINUTES,
            ),
            return_after_run: parse_bool(get(AUTO_SLEEP_RETURN_AFTER_RUN_KEY), d.return_after_run),
        }
    }

    /// Minutes before a fire to wake a sleeping workspace. The early wake
    /// is part of auto-sleep: with auto-sleep off, a workspace slept by hand
    /// wakes at fire time.
    pub fn effective_wake_early_minutes(&self) -> u32 {
        if self.auto_sleep_enabled {
            self.wake_early_minutes
        } else {
            0
        }
    }

    /// Whether a run-woken workspace goes back to sleep after the run. With
    /// auto-sleep off it always does (it was slept by hand); with it on, the
    /// setting decides.
    pub fn effective_return_after_run(&self) -> bool {
        !self.auto_sleep_enabled || self.return_after_run
    }
}

fn parse_bool(raw: Option<String>, default: bool) -> bool {
    match raw.as_deref().map(str::trim) {
        Some("true") => true,
        Some("false") => false,
        _ => default,
    }
}

fn parse_minutes(raw: Option<String>, default: u32, min: u32, max: u32) -> u32 {
    raw.and_then(|s| s.trim().parse::<i64>().ok())
        .map(|n| n.clamp(i64::from(min), i64::from(max)) as u32)
        .unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn with(pairs: &[(&str, &str)]) -> SleepSettings {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        SleepSettings::from_lookup(|key| map.get(key).cloned())
    }

    #[test]
    fn defaults_when_unset() {
        let s = with(&[]);
        assert_eq!(s, SleepSettings::default());
        assert!(!s.auto_sleep_enabled);
        assert_eq!(s.idle_minutes, 30);
        assert!(s.only_when_waiting);
        assert_eq!(s.wake_early_minutes, 2);
        assert!(s.return_after_run);
    }

    #[test]
    fn reads_stored_values_from_the_database() {
        let db = Database::open_in_memory().unwrap();
        for (k, v) in [
            (AUTO_SLEEP_ENABLED_KEY, "true"),
            (AUTO_SLEEP_IDLE_MINUTES_KEY, "45"),
            (AUTO_SLEEP_ONLY_WHEN_WAITING_KEY, "false"),
            (AUTO_SLEEP_WAKE_EARLY_MINUTES_KEY, "4"),
            (AUTO_SLEEP_RETURN_AFTER_RUN_KEY, "false"),
        ] {
            db.set_app_setting(k, v).unwrap();
        }
        assert_eq!(
            SleepSettings::load(&db),
            SleepSettings {
                auto_sleep_enabled: true,
                idle_minutes: 45,
                only_when_waiting: false,
                wake_early_minutes: 4,
                return_after_run: false,
            }
        );
    }

    #[test]
    fn clamps_minutes() {
        assert_eq!(
            with(&[(AUTO_SLEEP_WAKE_EARLY_MINUTES_KEY, "9")]).wake_early_minutes,
            5
        );
        assert_eq!(
            with(&[(AUTO_SLEEP_WAKE_EARLY_MINUTES_KEY, "-3")]).wake_early_minutes,
            0
        );
        assert_eq!(
            with(&[(AUTO_SLEEP_WAKE_EARLY_MINUTES_KEY, "0")]).wake_early_minutes,
            0
        );
        assert_eq!(
            with(&[(AUTO_SLEEP_IDLE_MINUTES_KEY, "0")]).idle_minutes,
            MIN_IDLE_MINUTES
        );
        assert_eq!(
            with(&[(AUTO_SLEEP_IDLE_MINUTES_KEY, "100000")]).idle_minutes,
            MAX_IDLE_MINUTES
        );
    }

    #[test]
    fn garbage_falls_back_to_each_default() {
        let s = with(&[
            (AUTO_SLEEP_ENABLED_KEY, "yes"),
            (AUTO_SLEEP_IDLE_MINUTES_KEY, "soon"),
            (AUTO_SLEEP_ONLY_WHEN_WAITING_KEY, "1"),
            (AUTO_SLEEP_WAKE_EARLY_MINUTES_KEY, ""),
            (AUTO_SLEEP_RETURN_AFTER_RUN_KEY, "nope"),
        ]);
        assert_eq!(s, SleepSettings::default());
    }

    #[test]
    fn early_wake_and_return_follow_auto_sleep() {
        let off = with(&[
            (AUTO_SLEEP_WAKE_EARLY_MINUTES_KEY, "5"),
            (AUTO_SLEEP_RETURN_AFTER_RUN_KEY, "false"),
        ]);
        assert_eq!(off.effective_wake_early_minutes(), 0);
        assert!(off.effective_return_after_run());

        let on = with(&[
            (AUTO_SLEEP_ENABLED_KEY, "true"),
            (AUTO_SLEEP_WAKE_EARLY_MINUTES_KEY, "5"),
            (AUTO_SLEEP_RETURN_AFTER_RUN_KEY, "false"),
        ]);
        assert_eq!(on.effective_wake_early_minutes(), 5);
        assert!(!on.effective_return_after_run());
    }
}
