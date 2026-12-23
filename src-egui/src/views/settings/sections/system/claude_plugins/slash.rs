//! Parse the chat shortcut as a navigation request. Only an explicit
//! button press on the settings page can install or change a plugin.

use super::*;

struct Intent<'a> {
    tab: Tab,
    action: Option<&'static str>,
    scope: PluginScope,
    target: Option<&'a str>,
}

fn parse(text: &str) -> Option<Intent<'_>> {
    let mut tokens = text.split_whitespace();
    let mut marketplace = match tokens.next()?.to_ascii_lowercase().as_str() {
        "/marketplace" => true,
        "/plugin" | "/plugins" => false,
        _ => return None,
    };
    let mut verb = tokens.next().unwrap_or("").to_ascii_lowercase();
    if !marketplace && verb == "marketplace" {
        marketplace = true;
        verb = tokens.next().unwrap_or("").to_ascii_lowercase();
    }
    let mut scope = PluginScope::User;
    let mut target = None;
    while let Some(token) = tokens.next() {
        if matches!(token, "--scope" | "-s") {
            scope = match tokens.next() {
                Some("project") => PluginScope::Project,
                Some("local") => PluginScope::Local,
                _ => PluginScope::User,
            };
        } else if target.is_none() && !token.starts_with('-') {
            target = Some(token);
        }
    }
    let (tab, action) = if marketplace {
        let action = match verb.as_str() {
            "add" => Some("marketplace-add"),
            "update" => Some("marketplace-update"),
            "remove" | "rm" => Some("marketplace-remove"),
            _ => {
                target = None;
                None
            }
        };
        (Tab::Marketplaces, action)
    } else {
        match verb.as_str() {
            "" | "help" => {
                target = None;
                (Tab::Available, None)
            }
            "manage" => {
                target = None;
                (Tab::Installed, None)
            }
            "available" | "browse" | "discover" => (Tab::Available, None),
            "install" => (Tab::Available, Some("install")),
            "enable" => (Tab::Installed, Some("enable")),
            "disable" => (Tab::Installed, Some("disable")),
            "update" => (Tab::Installed, Some("update")),
            "uninstall" | "remove" => (Tab::Installed, Some("uninstall")),
            _ => return None,
        }
    };
    Some(Intent {
        tab,
        action,
        scope,
        target,
    })
}

pub(crate) fn open(s: &mut AppState, workspace: &str, text: &str) -> bool {
    let root = text
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !matches!(root.as_str(), "/plugin" | "/plugins" | "/marketplace") {
        return false;
    }
    let Some(intent) = parse(text) else {
        return true;
    };
    let repo = s.workspace(workspace).map(|w| w.repository_id.clone());
    crate::views::settings::open_at(s, "claude-code-plugins");
    let st = &mut s.settings_ui.system.claude_plugins;
    if st.pending.is_some() {
        return true;
    }
    st.repo = repo;
    st.plugins = None;
    st.expanded = None;
    st.config = None;
    st.tab = intent.tab;
    st.error = None;
    st.message = None;
    st.intent = intent
        .action
        .zip(intent.target)
        .map(|(action, target)| (action, target.to_owned()));
    let target = intent.target.unwrap_or_default().to_string();
    match st.tab {
        Tab::Available => {
            st.available = Form {
                scope: intent.scope,
                ..Default::default()
            };
            if intent.action == Some("install") {
                st.available.target = target;
            } else {
                st.available.filter = target;
            }
        }
        Tab::Installed => st.installed_filter = target,
        Tab::Marketplaces => {
            st.markets = Form {
                scope: intent.scope,
                ..Default::default()
            };
            if intent.action == Some("marketplace-add") {
                st.markets.target = target;
            } else {
                st.markets.filter = target;
            }
        }
    }
    if let Some(cmd) = st.start(Task::List) {
        send(s, cmd);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_shortcuts_select_tabs_without_running_the_operation() {
        for (text, tab, scope, action, target) in [
            (
                "/plugins install -s project a@m",
                Tab::Available,
                PluginScope::Project,
                Some("install"),
                Some("a@m"),
            ),
            (
                "/plugin remove b --scope local",
                Tab::Installed,
                PluginScope::Local,
                Some("uninstall"),
                Some("b"),
            ),
            (
                "/plugin browse test",
                Tab::Available,
                PluginScope::User,
                None,
                Some("test"),
            ),
            (
                "/plugin marketplace rm lab",
                Tab::Marketplaces,
                PluginScope::User,
                Some("marketplace-remove"),
                Some("lab"),
            ),
            (
                "/marketplace add demo/tools -s local",
                Tab::Marketplaces,
                PluginScope::Local,
                Some("marketplace-add"),
                Some("demo/tools"),
            ),
            (
                "/PLUGIN manage",
                Tab::Installed,
                PluginScope::User,
                None,
                None,
            ),
        ] {
            let parsed = parse(text).unwrap();
            assert_eq!(
                (parsed.tab, parsed.scope, parsed.action, parsed.target),
                (tab, scope, action, target)
            );
        }
        assert!(parse("/plugin unknown").is_none());
        assert!(parse("/other command").is_none());
    }
}
