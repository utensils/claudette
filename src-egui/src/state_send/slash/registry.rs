//! A workspace owns project commands and usage. An ACP advertisement
//! belongs to one session and one provider, even across tab switches.
use crate::backend::chat_ops::egui_builtins;
use crate::chat_state::AgentUi;
use claudette::agent::AcpSlashCommand;
use claudette::slash_commands::{
    SlashCommand, antigravity_builtin_slash_commands, merge_acp_slash_commands,
    sort_commands_by_usage,
};
use std::collections::HashMap;
use std::sync::{LazyLock, OnceLock};

pub(super) static BUILTINS: LazyLock<Vec<SlashCommand>> = LazyLock::new(egui_builtins);

#[derive(Default, Debug)]
pub(crate) struct Registry {
    usage: HashMap<String, HashMap<String, i64>>,
    sessions: HashMap<String, Extras>,
    antigravity: HashMap<String, OnceLock<Vec<SlashCommand>>>,
}

#[derive(Debug)]
struct Extras {
    workspace: String,
    provider: Option<String>,
    source: &'static str,
    commands: Vec<AcpSlashCommand>,
    merged: OnceLock<Vec<SlashCommand>>,
}

impl Registry {
    pub(crate) fn forget_session(&mut self, cs: &str) {
        self.sessions.remove(cs);
    }

    pub(crate) fn forget_workspace(&mut self, ws: &str) {
        self.usage.remove(ws);
        self.antigravity.remove(ws);
        self.sessions.retain(|_, x| x.workspace != ws);
    }

    pub(crate) fn advertise(
        &mut self,
        ws: String,
        cs: String,
        provider: Option<String>,
        source: &'static str,
        commands: Vec<AcpSlashCommand>,
    ) {
        if commands.is_empty() {
            self.forget_session(&cs);
            return;
        }
        self.sessions.insert(
            cs,
            Extras {
                workspace: ws,
                provider,
                source,
                commands,
                merged: OnceLock::new(),
            },
        );
    }

    pub(crate) fn update(
        &mut self,
        ws: &str,
        base: &mut [SlashCommand],
        counts: HashMap<String, i64>,
    ) {
        let usage = self.usage.entry(ws.into()).or_default();
        // Multiple rapid invocations can complete on different workers.
        for (name, n) in counts {
            let count = usage.entry(name).or_default();
            *count = n.max(*count);
        }
        sort_commands_by_usage(base, usage);
        self.antigravity.entry(ws.into()).or_default().take();
        for entry in self.sessions.values_mut().filter(|x| x.workspace == ws) {
            entry.merged.take();
        }
    }
}

pub(crate) fn commands<'a>(
    agents: &'a AgentUi,
    ws: &str,
    cs: &str,
    provider: Option<&str>,
) -> &'a [SlashCommand] {
    let base = agents
        .slash
        .get(ws)
        .filter(|v| !v.is_empty())
        .unwrap_or(&BUILTINS);
    let registry = &agents.slash_registry;
    let merge = |cmds: &[AcpSlashCommand], source: &str| {
        let mut result = base.clone();
        merge_acp_slash_commands(&mut result, cmds, source);
        if let Some(usage) = registry.usage.get(ws) {
            sort_commands_by_usage(&mut result, usage);
        }
        result
    };
    if let Some(extra) = registry.sessions.get(cs)
        && extra.workspace == ws
        && extra.provider.as_deref() == provider
    {
        return extra
            .merged
            .get_or_init(|| merge(&extra.commands, extra.source));
    }
    if provider == Some("antigravity")
        && let Some(cache) = registry.antigravity.get(ws)
    {
        return cache.get_or_init(|| merge(&antigravity_builtin_slash_commands(), "antigravity"));
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_follow_their_provider_session_and_usage_without_hiding_builtins() {
        let mut ui = AgentUi::default();
        let ws = "sandbox";
        let base = ui.slash.entry(ws.into()).or_insert_with(egui_builtins);
        ui.slash_registry
            .update(ws, base, HashMap::from([("status".into(), 2)]));
        let provider = Some("antigravity");
        let has = |list: &[SlashCommand], name: &str| list.iter().any(|c| c.name == name);
        assert!(has(commands(&ui, ws, "a", provider), "grill-me"));
        let advertised = ["custom-qa", "/plan", "/allowed-tools"].map(|name| AcpSlashCommand {
            name: name.into(),
            description: "fixture".into(),
            input_hint: None,
        });
        ui.slash_registry.advertise(
            ws.into(),
            "a".into(),
            Some("antigravity".into()),
            "antigravity",
            advertised.into(),
        );
        let list = commands(&ui, ws, "a", provider);
        assert_eq!(list[0].name, "status");
        assert!(has(list, "custom-qa"));
        assert!(!has(list, "grill-me"));
        assert_eq!(list.iter().filter(|c| c.name == "plan").count(), 1);
        assert!(!has(list, "allowed-tools"));
        assert!(!has(commands(&ui, ws, "b", provider), "custom-qa"));
        assert!(!has(commands(&ui, ws, "a", Some("codex")), "custom-qa"));
        for count in [3, 1] {
            ui.slash_registry.update(
                ws,
                ui.slash.get_mut(ws).unwrap(),
                HashMap::from([("custom-qa".into(), count)]),
            );
            assert_eq!(commands(&ui, ws, "a", provider)[0].name, "custom-qa");
        }
        ui.slash_registry.forget_session("a");
        assert!(has(commands(&ui, ws, "a", provider), "grill-me"));
    }
}
