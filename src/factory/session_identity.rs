//! Who a factory run's chat session is: the tab name, and the model
//! selection the chat UI reads for it.
//!
//! The selection is the same pair of per-session settings the model picker
//! writes (`model:<session>` and `model_provider:<session>`), so the tab, the
//! composer's chip and a message the owner types into the session all name
//! the agent the run actually runs on.

use crate::db::Database;
use crate::factory::recipe::ResolvedRole;
use crate::model::{RecipeAgent, RoleKind};

/// The backend and model a run resolves to, as the chat UI names them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentIdentity {
    /// The backend id the model picker stores (`model_provider:`).
    pub backend_id: String,
    /// The backend as people call it: `Claude`, `Codex`, `Antigravity`.
    pub label: String,
    /// The model id the model picker stores (`model:`): the agent's own, or
    /// its backend's default when the agent leaves it unset.
    pub model: String,
}

/// The per-session setting holding a session's model.
pub fn model_key(chat_session_id: &str) -> String {
    format!("model:{chat_session_id}")
}

/// The per-session setting holding a session's backend.
pub fn provider_key(chat_session_id: &str) -> String {
    format!("model_provider:{chat_session_id}")
}

/// Record `identity` as the session's model selection, as the model picker
/// would.
pub fn write_selection(
    db: &Database,
    chat_session_id: &str,
    identity: &AgentIdentity,
) -> Result<(), rusqlite::Error> {
    db.set_app_setting(&model_key(chat_session_id), &identity.model)?;
    db.set_app_setting(&provider_key(chat_session_id), &identity.backend_id)
}

/// The session's stored `(backend, model)` selection, when both are set.
pub fn read_selection(
    db: &Database,
    chat_session_id: &str,
) -> Result<Option<(String, String)>, rusqlite::Error> {
    let model = db.get_app_setting(&model_key(chat_session_id))?;
    let provider = db.get_app_setting(&provider_key(chat_session_id))?;
    Ok(provider.zip(model))
}

/// How an agent appears in a session name: its backend, then what tells two
/// agents on one backend apart (an explicit model, the slash command or
/// skill it runs). `Codex`, `Claude (/security-review)`, `Claude (opus)`.
pub fn agent_name(agent: &RecipeAgent, identity: Option<&AgentIdentity>) -> String {
    let base = match identity {
        Some(id) if !id.label.trim().is_empty() => id.label.trim().to_string(),
        _ => agent
            .backend_id
            .as_deref()
            .map(str::trim)
            .filter(|b| !b.is_empty())
            .unwrap_or("default")
            .to_string(),
    };
    let mut extras = Vec::new();
    if let Some(model) = agent
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
    {
        extras.push(model.to_string());
    }
    if let Some(prompt) = &agent.prompt {
        for name in [&prompt.command, &prompt.skill].into_iter().flatten() {
            let name = name.trim().trim_start_matches('/');
            if !name.is_empty() {
                extras.push(format!("/{name}"));
            }
        }
    }
    if extras.is_empty() {
        base
    } else {
        format!("{base} ({})", extras.join(", "))
    }
}

/// `Review`, then the role's label unless it only repeats `Review`.
fn review_prefix(role: &ResolvedRole) -> String {
    let label = match role.label.trim() {
        "" => role.id.trim(),
        l => l,
    };
    if label.is_empty() || label.eq_ignore_ascii_case("review") {
        "Review".to_string()
    } else {
        format!("Review · {label}")
    }
}

/// A reviewer's session: `Review · Codex`, `Review · Security · Claude`.
pub fn review_session_name(role: &ResolvedRole, agent_name: &str) -> String {
    format!("{} · {agent_name}", review_prefix(role))
}

/// A review group's merge session: `Review · merge`.
pub fn merge_session_name(role: &ResolvedRole) -> String {
    format!("{} · merge", review_prefix(role))
}

/// An implement or fix run's session: `Implement · <task>`, with the agent
/// added when the role has more than one agent it could run on.
pub fn worker_session_name(
    kind: RoleKind,
    task_title: &str,
    role: &ResolvedRole,
    agent_name: &str,
) -> String {
    let verb = match kind {
        RoleKind::Fix => "Fix",
        _ => "Implement",
    };
    if role.agents.len() + role.fallback.len() > 1 {
        format!("{verb} · {task_title} · {agent_name}")
    } else {
        format!("{verb} · {task_title}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::PromptSource;

    fn role(label: &str, agents: Vec<RecipeAgent>) -> ResolvedRole {
        ResolvedRole {
            id: "review".into(),
            kind: RoleKind::Review,
            label: label.into(),
            agents,
            merge: None,
            prompt: PromptSource::default(),
            permission: "review".into(),
            timeout_minutes: Some(30),
            fallback: Vec::new(),
            use_when: String::new(),
            review_loop: None,
        }
    }

    fn agent(backend: &str) -> RecipeAgent {
        RecipeAgent {
            backend_id: Some(backend.into()),
            ..Default::default()
        }
    }

    fn identity(backend: &str, label: &str, model: &str) -> AgentIdentity {
        AgentIdentity {
            backend_id: backend.into(),
            label: label.into(),
            model: model.into(),
        }
    }

    #[test]
    fn a_three_agent_review_group_names_each_agent_and_the_merge() {
        let mut security = agent("anthropic");
        security.prompt = Some(PromptSource {
            command: Some("security-review".into()),
            ..Default::default()
        });
        let agents = vec![agent("codex"), agent("antigravity"), security.clone()];
        let role = role("Review", agents.clone());
        let ids = [
            identity("codex", "Codex", "gpt-6.2-sol"),
            identity("antigravity", "Antigravity", "gemini-4-neon"),
            identity("anthropic", "Claude", "opus"),
        ];
        let names: Vec<String> = agents
            .iter()
            .zip(&ids)
            .map(|(a, id)| review_session_name(&role, &agent_name(a, Some(id))))
            .collect();
        assert_eq!(
            names,
            [
                "Review · Codex",
                "Review · Antigravity",
                "Review · Claude (/security-review)",
            ]
        );
        assert_eq!(merge_session_name(&role), "Review · merge");
    }

    #[test]
    fn a_role_label_other_than_review_is_kept_and_review_is_never_doubled() {
        let named = role("Security", vec![agent("codex")]);
        let codex = identity("codex", "Codex", "m");
        let name = agent_name(&agent("codex"), Some(&codex));
        assert_eq!(
            review_session_name(&named, &name),
            "Review · Security · Codex"
        );
        assert_eq!(merge_session_name(&named), "Review · Security · merge");
        let unlabelled = role("", vec![agent("codex")]);
        assert_eq!(review_session_name(&unlabelled, &name), "Review · Codex");
        let lower = role("review", vec![agent("codex")]);
        assert_eq!(review_session_name(&lower, &name), "Review · Codex");
    }

    #[test]
    fn a_single_agent_worker_role_keeps_the_task_name() {
        let mut implement = role("Implement", vec![agent("anthropic")]);
        implement.kind = RoleKind::Implement;
        let claude = identity("anthropic", "Claude", "opus");
        let name = agent_name(&agent("anthropic"), Some(&claude));
        assert_eq!(
            worker_session_name(RoleKind::Implement, "Add login", &implement, &name),
            "Implement · Add login"
        );
        implement.fallback = vec![agent("codex")];
        assert_eq!(
            worker_session_name(RoleKind::Fix, "Add login", &implement, &name),
            "Fix · Add login · Claude"
        );
    }

    #[test]
    fn an_explicit_model_and_a_slash_command_tell_agents_apart() {
        let mut a = agent("anthropic");
        a.model = Some("sonnet".into());
        a.prompt = Some(PromptSource {
            command: Some("/audit".into()),
            ..Default::default()
        });
        let claude = identity("anthropic", "Claude", "sonnet");
        assert_eq!(agent_name(&a, Some(&claude)), "Claude (sonnet, /audit)");
        // Unresolved: the backend id stands in, or `default`.
        assert_eq!(agent_name(&agent("ollama"), None), "ollama");
        assert_eq!(agent_name(&RecipeAgent::default(), None), "default");
    }

    #[test]
    fn the_selection_is_the_pair_the_model_picker_stores() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("c.db")).unwrap();
        assert_eq!(read_selection(&db, "s1").unwrap(), None);
        write_selection(&db, "s1", &identity("codex", "Codex", "gpt-6.2-sol")).unwrap();
        assert_eq!(
            db.get_app_setting("model:s1").unwrap().as_deref(),
            Some("gpt-6.2-sol")
        );
        assert_eq!(
            db.get_app_setting("model_provider:s1").unwrap().as_deref(),
            Some("codex")
        );
        assert_eq!(
            read_selection(&db, "s1").unwrap(),
            Some(("codex".into(), "gpt-6.2-sol".into()))
        );
    }
}
