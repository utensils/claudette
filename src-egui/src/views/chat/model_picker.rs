//! The composer's grouped model picker: Claude Code's curated models, then each enabled
//! backend's models under its provider name (Codex, Antigravity, Ollama,
//! custom endpoints), gated by the Settings → Models switches. Older
//! versions sit behind per-provider "More" disclosures. The chosen row
//! supplies thinking, effort, fast mode and context to the toolbar.

use crate::backend::BackendGates;
use claudette::agent_backend::{AgentBackendConfig, AgentBackendKind};

mod popup;
pub(crate) use popup::{open, show as popup};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Caps {
    pub thinking: bool,
    pub effort: bool,
    pub fast: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PickerModel {
    pub id: String,
    pub label: String,
    pub group: String,
    /// `None` for Claude Code's own models.
    pub backend_id: Option<String>,
    pub legacy: bool,
    pub caps: Caps,
    pub context_tokens: u32,
}

impl PickerModel {
    /// The one model billed as extra usage.
    pub(crate) fn extra_usage(&self) -> bool {
        self.backend_id.is_none() && self.id == "claude-sonnet-4-6[1m]"
    }

    pub(crate) fn available(&self) -> bool {
        !*claude_models::DISABLE_1M || self.context_tokens < claude_models::LONG
    }
}

mod providers;
use crate::claude_models::{self, Effort};
pub use providers::distinct_labels;

fn claude_models() -> Vec<PickerModel> {
    claude_models::ALL
        .iter()
        .map(|m| PickerModel {
            id: m.id.to_owned(),
            label: m.label.to_owned(),
            group: "Claude Code".into(),
            backend_id: None,
            legacy: m.legacy,
            caps: Caps {
                thinking: true,
                effort: m.effort != Effort::Fixed,
                fast: m.fast,
            },
            context_tokens: m.context,
        })
        .collect()
}

/// `shouldExposeBackendModels`.
pub fn exposes(backend: &AgentBackendConfig, gates: BackendGates) -> bool {
    if !backend.enabled || backend.id == "anthropic" {
        return false;
    }
    match backend.kind {
        AgentBackendKind::CodexSubscription => false,
        AgentBackendKind::CodexNative => gates.codex,
        AgentBackendKind::Antigravity => gates.antigravity,
        _ => gates.alternative,
    }
}

/// `buildModelRegistry`.
pub fn registry(backends: &[AgentBackendConfig], gates: Option<BackendGates>) -> Vec<PickerModel> {
    let mut out = claude_models();
    if let Some(gates) = gates {
        let labels = distinct_labels(backends);
        for b in backends.iter().filter(|b| exposes(b, gates)) {
            providers::append(&mut out, b, &labels[&b.id]);
        }
    }
    out
}

pub fn find<'a>(
    models: &'a [PickerModel],
    id: Option<&str>,
    backend_id: Option<&str>,
) -> Option<&'a PickerModel> {
    let id = id?;
    models
        .iter()
        .find(|m| m.id == id && m.backend_id.as_deref() == backend_id)
        .or_else(|| models.iter().find(|m| m.id == id))
        .or_else(|| {
            if !matches!(backend_id, None | Some("" | "anthropic")) {
                return None;
            }
            let row = claude_models::get(id)?;
            models
                .iter()
                .find(|m| m.backend_id.is_none() && m.id == row.id)
        })
}

/// Capabilities for the built-in rows. Other providers
/// keep their own reasoning levels and never inherit Claude's Max.
pub fn efforts(model: Option<&PickerModel>) -> &'static [&'static str] {
    match model {
        Some(m) if !m.caps.effort && m.group != "Codex" => &[],
        Some(m)
            if m.backend_id.is_none()
                && claude_models::get(&m.id).is_some_and(|m| m.effort == Effort::Adjustable) =>
        {
            &["low", "medium", "high", "max"]
        }
        Some(m) if m.backend_id.is_none() => &["low", "medium", "high", "xhigh", "max"],
        _ => &["low", "medium", "high", "xhigh"],
    }
}

/// An effort level's name.
pub fn effort_label(level: &str) -> &'static str {
    crate::i18n::t(
        "chat",
        match level {
            "auto" => "effort_level_auto",
            "low" => "effort_level_low",
            "medium" => "effort_level_medium",
            "high" => "effort_level_high",
            "xhigh" => "effort_level_xhigh",
            _ => "effort_level_max",
        },
    )
}

pub fn format_context(tokens: u32) -> String {
    if tokens >= 1_000_000 {
        format!("{}M", tokens / 1_000_000)
    } else {
        format!("{}K", tokens / 1000)
    }
}

/// Distinct groups in registry order.
pub fn groups(models: &[PickerModel]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in models {
        if !out.contains(&m.group) {
            out.push(m.group.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ON: BackendGates = BackendGates {
        alternative: true,
        codex: true,
        antigravity: true,
    };

    #[test]
    fn legacy_and_current_claude_choices_keep_their_context_and_capabilities() {
        let all = registry(&[], None);
        let get = |id: &str| find(&all, Some(id), None).unwrap();
        assert_eq!(all.len(), 22);
        for (id, label) in [("opus", "Opus 5.6"), ("sonnet", "Sonnet 5.6")] {
            let row = get(id);
            assert_eq!(row.label, label);
            assert!(!row.legacy && !row.caps.fast);
            assert_eq!(row.context_tokens, 1_000_000);
            assert!(efforts(Some(row)).contains(&"max"));
            assert!(efforts(Some(row)).contains(&"xhigh"));
            let pinned = format!("claude-{id}-5-6");
            assert_eq!(get(&pinned).label, label);
        }
        for (id, fast) in [
            ("claude-opus-5-5", true),
            ("claude-sonnet-5-5", false),
            ("claude-sonnet-5", false),
        ] {
            let row = get(id);
            assert!(row.legacy);
            assert_eq!(row.caps.fast, fast);
            assert_eq!(row.context_tokens, 1_000_000);
            assert!(efforts(Some(row)).contains(&"max"));
            assert!(efforts(Some(row)).contains(&"xhigh"));
        }
        assert_eq!(all.iter().filter(|m| !m.legacy).count(), 4);
        for id in [
            "claude-fable-5",
            "claude-opus-4-8",
            "claude-opus-4-7",
            "claude-opus-4-6",
            "claude-sonnet-4-6",
        ] {
            let small = get(id);
            let long = get(&format!("{id}[1m]"));
            assert!(small.legacy && long.legacy);
            assert_eq!(small.context_tokens, 200_000);
            assert_eq!(long.context_tokens, 1_000_000);
            assert_eq!(small.caps, long.caps);
        }
        assert!(efforts(Some(get("claude-opus-4-7[1m]"))).contains(&"xhigh"));
        assert_eq!(
            efforts(Some(get("claude-opus-4-6"))),
            ["low", "medium", "high", "max"]
        );
        for id in ["claude-haiku-3-5", "claude-sonnet-4-5", "claude-opus-4-5"] {
            assert!(efforts(Some(get(id))).is_empty());
            assert!(!get(id).caps.fast);
        }
    }

    #[test]
    fn discovered_and_custom_models_keep_their_provider_and_version_groups() {
        let mut b = AgentBackendConfig::builtin_openai_api();
        b.enabled = true;
        let entry = |id: &str| claudette::agent_backend::AgentBackendModel {
            id: id.into(),
            label: String::new(),
            context_window_tokens: 1234,
            discovered: true,
        };
        b.discovered_models = [
            "gpt-6.1",
            "gpt-6.3",
            "gpt-6.2-sol",
            "gpt-6.2-astra",
            "custom",
            "gpt-6.3",
        ]
        .map(entry)
        .to_vec();
        b.manual_models = vec![entry("gpt-5.9")];
        let list = |b: &AgentBackendConfig| {
            registry(std::slice::from_ref(b), Some(ON))
                .into_iter()
                .filter(|m| m.backend_id.as_deref() == Some(&b.id))
                .map(|m| (m.id, m.legacy))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            list(&b),
            [
                ("gpt-6.3", false),
                ("gpt-6.2-astra", false),
                ("gpt-6.2-sol", false),
                ("gpt-6.1", true),
                ("gpt-5.9", false),
                ("custom", false)
            ]
            .map(|(id, old)| (id.to_string(), old))
        );
        b.hidden_models = vec!["gpt-6.3".into(), "gpt-6.2-sol".into()];
        b.default_model = Some("gpt-6.3".into());
        let shown = list(&b);
        assert!(shown.iter().all(|(id, old)| id != "gpt-6.2-sol" && !old));
        assert!(shown.iter().any(|(id, _)| id == "gpt-6.3"));
    }

    #[test]
    fn repeated_provider_labels_stay_distinct_across_disabled_rows() {
        let mut a = AgentBackendConfig::builtin_openai_api();
        a.label = "QA".into();
        a.enabled = false;
        let mut b = a.clone();
        b.id = "second".into();
        b.enabled = true;
        let labels = distinct_labels(&[
            a,
            b,
            AgentBackendConfig::builtin_codex_subscription(),
            AgentBackendConfig::builtin_codex_native(),
        ]);
        assert_eq!(labels["second"], "QA (2)");
        assert_eq!(
            labels[&AgentBackendConfig::builtin_codex_native().id],
            "Codex"
        );
    }

    #[test]
    fn claude_rows_come_first_with_legacy_behind_more() {
        let m = registry(&[], None);
        assert_eq!(m[0].id, "opus");
        assert_eq!(m[0].label, "Opus 5.6");
        assert_eq!(m[1].label, "Sonnet 5.6");
        assert!(
            m.iter()
                .any(|x| x.id == "claude-opus-5-5" && x.label == "Opus 5.5" && x.legacy)
        );
        assert!(
            m.iter()
                .any(|x| x.id == "claude-fable-5-2" && !x.legacy && x.caps.fast)
        );
        assert!(m.iter().any(|x| x.legacy));
        assert!(m.iter().all(|x| x.backend_id.is_none()));
    }

    #[test]
    fn backends_contribute_groups_by_gate() {
        let codex = AgentBackendConfig::builtin_codex_native();
        let agy = AgentBackendConfig::builtin_antigravity();
        let mut ollama = AgentBackendConfig::builtin_ollama();
        ollama.enabled = true;
        ollama.manual_models = vec![claudette::agent_backend::AgentBackendModel {
            id: "qwen3".into(),
            label: String::new(),
            context_window_tokens: 0,
            discovered: false,
        }];
        let list = vec![
            AgentBackendConfig::builtin_anthropic(),
            codex.clone(),
            agy.clone(),
            ollama.clone(),
        ];
        let m = registry(&list, Some(ON));
        let g = groups(&m);
        assert_eq!(g[0], "Claude Code");
        assert!(g.contains(&"Codex".to_string()));
        let q = m.iter().find(|x| x.id == "qwen3").unwrap();
        assert_eq!(q.label, "qwen3");
        assert_eq!(q.backend_id.as_deref(), Some("ollama"));
        assert_eq!(q.context_tokens, ollama.context_window_default);
        let off = registry(
            &list,
            Some(BackendGates {
                alternative: false,
                codex: false,
                antigravity: true,
            }),
        );
        assert!(!groups(&off).contains(&"Codex".to_string()));
        assert!(!off.iter().any(|x| x.id == "qwen3"));
    }

    #[test]
    fn hidden_models_drop_out_except_the_default() {
        let mut b = AgentBackendConfig::builtin_codex_native();
        let first = b.manual_models[0].id.clone();
        let second = b.manual_models.get(1).map(|m| m.id.clone());
        b.hidden_models = vec![first.clone()];
        if let Some(s) = &second {
            b.hidden_models.push(s.clone());
            b.default_model = Some(s.clone());
        }
        let m = registry(&[b], Some(ON));
        assert!(!m.iter().any(|x| x.id == first));
        if let Some(s) = second {
            assert!(m.iter().any(|x| x.id == s));
        }
    }

    #[test]
    fn lookup_and_context_labels() {
        let m = registry(&[], None);
        assert_eq!(find(&m, Some("haiku"), None).unwrap().label, "Haiku 5.5");
        assert!(find(&m, None, None).is_none());
        assert_eq!(format_context(1_000_000), "1M");
        assert_eq!(format_context(272_000), "272K");
    }
}
