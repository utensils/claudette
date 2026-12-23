//! `DangerousFlagBadge`: the workspace's chats run with
//! `--dangerously-skip-permissions`. Read from the flag settings the shell
//! already holds (`claude_flags_store`'s keys), kept current by [`remember`].

use crate::backend::settings::agents::ops::FlagState;
use crate::state::AppState;

const FLAG: &str = "--dangerously-skip-permissions";

fn keys(repo: Option<&str>) -> (String, String) {
    let scope = repo.map(|id| format!("repo:{id}:")).unwrap_or_default();
    let base = format!("{scope}claude_flag:{FLAG}");
    (format!("{base}:enabled"), format!("{base}:override"))
}

pub(super) fn active(s: &AppState, ws: &str) -> bool {
    if crate::backend::remote::ids::is_remote(ws) {
        return false;
    }
    let on = |key: &str| s.settings.get(key).map(String::as_str) == Some("true");
    if let Some(repo) = s.workspace(ws).map(|w| w.repository_id.as_str()) {
        let (enabled, overridden) = keys(Some(repo));
        if on(&overridden) {
            return on(&enabled);
        }
    }
    on(&keys(None).0)
}

/// Mirror a just-saved flag state into the settings map.
pub fn remember(s: &mut AppState, repo: Option<&str>, state: &FlagState) {
    let scope = repo.map(|id| format!("repo:{id}:")).unwrap_or_default();
    let prefix = format!("{scope}claude_flag:");
    s.settings.retain(|key, _| !key.starts_with(&prefix));
    let flags = if repo.is_some() {
        &state.repo
    } else {
        &state.global
    };
    for (name, flag) in flags {
        let mut set = |key: &str, value: String| {
            s.settings.insert(format!("{prefix}{name}:{key}"), value);
        };
        set("enabled", flag.enabled.to_string());
        set("value", flag.value.clone().unwrap_or_default());
        if repo.is_some() {
            set("override", "true".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::settings::agents::ops::FlagVal;

    #[test]
    fn a_repository_override_wins_over_the_global_flag() {
        let mut s = AppState {
            workspaces: vec![crate::os::fixtures::workspace("w", "r", "one")],
            ..Default::default()
        };
        let state = |enabled| {
            let flag = FlagVal {
                enabled,
                value: None,
            };
            FlagState {
                global: [(FLAG.to_string(), flag.clone())].into(),
                repo: [(FLAG.to_string(), flag)].into(),
            }
        };
        assert!(!active(&s, "w"));
        remember(&mut s, None, &state(true));
        assert!(active(&s, "w"));
        remember(&mut s, Some("r"), &state(false));
        assert!(!active(&s, "w"));
        // Removing the override falls back to the global flag.
        remember(
            &mut s,
            Some("r"),
            &FlagState {
                global: Default::default(),
                repo: Default::default(),
            },
        );
        assert!(active(&s, "w"));
    }
}
