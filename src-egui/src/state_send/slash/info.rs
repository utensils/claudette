//! Local markdown output for /help and /status.
use super::{AppState, SlashCommand, t, tf};
use claudette::slash_commands::NativeKind;

fn command_line(cmd: &SlashCommand, commands: &[SlashCommand]) -> String {
    let mut line = format!("- `/{}", cmd.name);
    if let Some(hint) = &cmd.argument_hint {
        line.push(' ');
        line.push_str(hint);
    }
    line.push('`');
    let aliases = cmd
        .aliases
        .iter()
        .filter(|a| !super::shadow(commands, a, a))
        .map(|a| format!("/{a}"))
        .collect::<Vec<_>>()
        .join(", ");
    if !aliases.is_empty() {
        line.push_str(&format!(
            "  ({})",
            tf("chat", "slash_help_alias", &[("aliases", &aliases)])
        ));
    }
    if !cmd.description.trim().is_empty() {
        line.push_str(" — ");
        line.push_str(&cmd.description);
    }
    line
}

pub(super) fn help(commands: &[SlashCommand]) -> String {
    use NativeKind::*;
    let mut sorted = commands.iter().collect::<Vec<_>>();
    sorted.sort_by_cached_key(|cmd| cmd.name.to_lowercase());
    let mut sections = Vec::new();
    let mut native = false;
    for (source, kind, heading) in [
        ("builtin", Some(LocalAction), "slash_help_actions"),
        ("builtin", Some(SettingsRoute), "slash_help_settings"),
        ("builtin", Some(HarnessAction), "slash_help_agent_actions"),
        (
            "builtin",
            Some(PromptExpansion),
            "slash_help_prompt_expansions",
        ),
        ("project", None, "slash_help_project"),
        ("user", None, "slash_help_user"),
        ("plugin", None, "slash_help_plugin"),
        ("acp", None, "slash_help_agent_actions"),
    ] {
        let mut entries = sorted
            .iter()
            .filter(|c| c.source == source && (kind.is_none() || c.kind == kind))
            .map(|c| command_line(c, commands))
            .peekable();
        if entries.peek().is_none() {
            continue;
        }
        if kind.is_some() && !native {
            sections.push(format!("**{}**", t("chat", "slash_help_native")));
            native = true;
        }
        let label = t("chat", heading);
        let title = if kind.is_some() {
            format!("_{label}_")
        } else {
            format!("**{label}**")
        };
        sections.push(format!(
            "{title}\n{}",
            entries.collect::<Vec<_>>().join("\n")
        ));
    }
    if sections.is_empty() {
        t("chat", "slash_help_none").into()
    } else {
        sections.join("\n\n")
    }
}

pub(super) fn on_off(enabled: bool) -> &'static str {
    t(
        "chat",
        if enabled {
            "overflow_on"
        } else {
            "overflow_off"
        },
    )
}

/// `agentStatusLabel`: an error carries its message.
fn agent_label(status: &claudette::model::AgentStatus) -> String {
    match status {
        claudette::model::AgentStatus::Error(error) => {
            tf("chat", "slash_status_agent_error", &[("error", error)])
        }
        other => other.label().to_string(),
    }
}

pub(super) fn status(s: &AppState, ws: &str, cs: &str) -> String {
    let Some(w) = s.workspace(ws) else {
        return tf("chat", "slash_no_workspace", &[("command", &"/status")]);
    };
    let name = s
        .repos
        .iter()
        .find(|r| r.id == w.repository_id)
        .map_or(t("chat", "slash_status_unknown_repo"), |r| r.name.as_str());
    let options = &s.composers[cs].options;
    let status = if s.session_running(cs) {
        "Running".to_string()
    } else {
        agent_label(&w.agent_status)
    };
    let lines = [
        ("slash_status_repo", name),
        ("slash_status_branch", w.branch_name.as_str()),
        ("slash_status_agent", status.as_str()),
        (
            "slash_status_model",
            options.model.as_deref().unwrap_or("opus"),
        ),
        (
            "slash_status_permission",
            crate::project::permission_level_name(crate::project::session_permission_level(
                s,
                cs,
                &options.permission_level,
            )),
        ),
        ("slash_status_plan_mode", on_off(options.plan_mode)),
        ("slash_status_fast", on_off(options.fast)),
        ("slash_status_thinking", on_off(options.thinking)),
        ("slash_status_chrome", on_off(options.chrome)),
        (
            "slash_status_effort",
            options.effort.as_deref().unwrap_or("auto"),
        ),
    ];
    let mut lines = lines
        .into_iter()
        .map(|(k, v)| tf("chat", k, &[("value", &v)]))
        .collect::<Vec<_>>();
    if let Some(paths) = s.agents.session_dirs.get(cs).filter(|p| !p.is_empty()) {
        lines.push(tf(
            "chat",
            "slash_status_additional_dirs",
            &[("value", &paths.join(", "))],
        ));
    }
    lines.join("\n")
}
