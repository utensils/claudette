//! Usage and the model list for remote callers (mobile area
//! "usage", `crate::model::capabilities::usage`). Each function reuses the
//! query the desktop's own command runs; this module only picks the
//! fields a phone needs.

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::OpsError;
use crate::agent_backend::{AgentBackendConfig, AgentBackendKind};
use crate::metrics::{self, MetricsRange};
use crate::model::DashboardMetrics;
use crate::model::usage_breakdown::ModelCost;

/// Usage over one window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RangeUsage {
    /// The dashboard's cost figure, estimated costs included.
    pub cost_usd: f64,
    /// Agent sessions started in the window.
    pub sessions: u32,
    /// Successful share of the sessions that ended, 0.0 to 1.0.
    pub success_rate: f32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// Cache reads over all input, 0.0 to 1.0.
    pub cache_hit_rate: f32,
    /// `cost_usd` split by model, most expensive first; sums to `cost_usd`.
    /// Its `None` row is cost with no model recorded. Feature
    /// `usage_by_model`; absent from replies of hosts without it.
    #[serde(default)]
    pub by_model: Vec<ModelCost>,
}

impl From<DashboardMetrics> for RangeUsage {
    fn from(m: DashboardMetrics) -> Self {
        Self {
            cost_usd: m.cost_30d_usd,
            sessions: m.sessions_today,
            success_rate: m.success_rate_30d,
            input_tokens: m.total_input_tokens_30d,
            output_tokens: m.total_output_tokens_30d,
            cache_hit_rate: m.cache_hit_rate_30d,
            by_model: Vec::new(),
        }
    }
}

/// The `get_usage_summary` result. Windows are local calendar days, as
/// on the desktop dashboard (`today` is the current local day, `30d` the
/// last 30 including today).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageSummary {
    pub today: RangeUsage,
    #[serde(rename = "30d")]
    pub thirty_days: RangeUsage,
}

/// Usage for today and the last 30 days, from the desktop dashboard's
/// query, with its cost split by model
/// ([`metrics::dashboard_metrics_with_cost_by_model`]).
pub fn usage_summary(db_path: &Path) -> Result<UsageSummary, OpsError> {
    let range = |range| -> Result<RangeUsage, OpsError> {
        let (m, by_model) = metrics::dashboard_metrics_with_cost_by_model(db_path, range)?;
        Ok(RangeUsage {
            by_model,
            ..m.into()
        })
    };
    Ok(UsageSummary {
        today: range(MetricsRange::Today)?,
        thirty_days: range(MetricsRange::ThirtyDays)?,
    })
}

/// One model a backend offers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelEntry {
    pub id: String,
    pub label: String,
    pub context_window_tokens: u32,
}

/// One backend a new chat can use. Never carries host details: no base
/// URL, command, arguments, auth reference or secret state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackendEntry {
    pub id: String,
    pub label: String,
    /// The backend kind's wire name (`anthropic`, `codex_native`, ...).
    pub kind: AgentBackendKind,
    #[serde(default)]
    pub default_model: Option<String>,
    /// The backend's own models (manual first, then discovered), less the
    /// ones hidden in Settings; the default model is always listed. Empty
    /// for the built-in Claude Code backend, whose curated list lives in
    /// the client (`modelRegistry.ts`).
    pub models: Vec<ModelEntry>,
    pub supports_thinking: bool,
    pub supports_effort: bool,
    pub supports_fast_mode: bool,
    /// Which effort scale the client shows: `claude`, `codex` or
    /// `antigravity` (the desktop's `reasoningVariantForModel`). The
    /// levels themselves, and Claude's per-model limits, are client-side.
    pub reasoning: String,
}

/// The `list_models` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelList {
    pub backends: Vec<BackendEntry>,
    pub default_backend_id: String,
}

fn reasoning_variant(backend: &AgentBackendConfig) -> &'static str {
    match backend.kind {
        AgentBackendKind::CodexNative => "codex",
        AgentBackendKind::Antigravity => "antigravity",
        _ if matches!(backend.id.as_str(), "codex" | "experimental-codex") => "codex",
        _ if backend.id == "antigravity" => "antigravity",
        _ => "claude",
    }
}

/// The desktop's provider switches (Settings > Models), as the backend
/// enforces them when a chat is sent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProviderGates {
    /// "Agent providers": Ollama, OpenAI API and custom providers.
    pub alternative_backends: bool,
    pub codex: bool,
    pub antigravity: bool,
}

/// Whether the desktop's model picker offers `backend`: the desktop's
/// `shouldExposeBackendModels` (`modelRegistry.ts`), except that the
/// built-in Claude Code backend is listed (with its curated models
/// client-side) rather than skipped.
pub fn backend_is_offered(backend: &AgentBackendConfig, gates: ProviderGates) -> bool {
    if !backend.enabled {
        return false;
    }
    if backend.id == "anthropic" {
        return true;
    }
    match backend.kind {
        AgentBackendKind::CodexSubscription => false,
        AgentBackendKind::CodexNative => gates.codex,
        AgentBackendKind::Antigravity => gates.antigravity,
        _ => gates.alternative_backends,
    }
}

/// Project the desktop's `list_agent_backends` reply to what a new chat
/// needs: the backends the desktop's picker offers under `gates`, and no
/// host details.
pub fn model_list(
    backends: &[AgentBackendConfig],
    default_backend_id: &str,
    gates: ProviderGates,
) -> ModelList {
    let backends = backends
        .iter()
        .filter(|b| backend_is_offered(b, gates))
        .map(|b| {
            let hidden: HashSet<&str> = b.hidden_models.iter().map(String::as_str).collect();
            let mut seen = HashSet::new();
            let models = b
                .manual_models
                .iter()
                .chain(&b.discovered_models)
                .filter(|m| {
                    !hidden.contains(m.id.as_str()) || b.default_model.as_deref() == Some(&m.id)
                })
                .filter(|m| seen.insert(m.id.clone()))
                .map(|m| ModelEntry {
                    id: m.id.clone(),
                    label: m.label.clone(),
                    context_window_tokens: m.context_window_tokens,
                })
                .collect();
            BackendEntry {
                id: b.id.clone(),
                label: b.label.clone(),
                kind: b.kind,
                default_model: b.default_model.clone(),
                models,
                supports_thinking: b.capabilities.thinking,
                supports_effort: b.capabilities.effort,
                supports_fast_mode: b.capabilities.fast_mode,
                reasoning: reasoning_variant(b).to_string(),
            }
        })
        .collect::<Vec<BackendEntry>>();
    // A default whose backend is switched off or disabled is not offered:
    // fall back to the built-in Claude Code backend, as a new chat would.
    let default_backend_id = [default_backend_id, "anthropic"]
        .into_iter()
        .find(|id| backends.iter().any(|b| b.id == *id))
        .or_else(|| backends.first().map(|b| b.id.as_str()))
        .unwrap_or("anthropic")
        .to_string();
    ModelList {
        backends,
        default_backend_id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_backend::AgentBackendModel;
    use crate::db::Database;

    fn seed(db: &Database) {
        use crate::db::test_support::{make_repo, make_workspace};
        db.insert_repository(&make_repo("r1", "/tmp/r1", "r1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "w1"))
            .unwrap();
        let session = db.default_session_id_for_workspace("w1").unwrap().unwrap();
        let c = db.conn();
        // Today: $1.25 over two messages. Ten days ago: $3.00.
        for (id, cost, inp, out, age) in [
            ("m1", 1.0, 100, 10, "-1 minutes"),
            ("m2", 0.25, 50, 5, "-2 minutes"),
            ("m3", 3.0, 1000, 100, "-10 days"),
        ] {
            c.execute(
                "INSERT INTO chat_messages (id, workspace_id, chat_session_id, role, content,
                     cost_usd, input_tokens, output_tokens, created_at)
                 VALUES (?1, 'w1', ?2, 'assistant', '', ?3, ?4, ?5, datetime('now', ?6))",
                rusqlite::params![id, session, cost, inp, out, age],
            )
            .unwrap();
        }
        c.execute_batch(
            "INSERT INTO agent_sessions (id, workspace_id, repository_id, started_at, last_message_at, ended_at, completed_ok)
                 VALUES ('a1', 'w1', 'r1', datetime('now', '-3 minutes'), datetime('now'), datetime('now'), 1),
                        ('a2', 'w1', 'r1', datetime('now', '-11 days'), datetime('now', '-11 days'), datetime('now', '-11 days'), 0);",
        )
        .unwrap();
    }

    /// Both windows over a seeded database, matching the dashboard query.
    #[test]
    fn usage_summary_covers_today_and_thirty_days() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        seed(&Database::open(&path).unwrap());

        let summary = usage_summary(&path).unwrap();
        assert!((summary.today.cost_usd - 1.25).abs() < 1e-9);
        assert_eq!(summary.today.input_tokens, 150);
        assert_eq!(summary.today.sessions, 1);
        assert_eq!(summary.today.success_rate, 1.0);
        assert!((summary.thirty_days.cost_usd - 4.25).abs() < 1e-9);
        assert_eq!(summary.thirty_days.output_tokens, 115);
        assert_eq!(summary.thirty_days.sessions, 2);
        assert_eq!(summary.thirty_days.success_rate, 0.5);

        let dash =
            metrics::dashboard_metrics_in_range(&path, Some(MetricsRange::ThirtyDays)).unwrap();
        assert_eq!(summary.thirty_days.cost_usd, dash.cost_30d_usd);

        // With no per-turn rows, all cost is the no-model row.
        for r in [&summary.today, &summary.thirty_days] {
            assert_eq!(r.by_model.len(), 1);
            assert_eq!(r.by_model[0].model, None);
            assert!((r.by_model[0].cost_usd - r.cost_usd).abs() < 1e-9);
        }

        let wire = serde_json::to_value(&summary).unwrap();
        assert!(wire.get("30d").is_some() && wire.get("today").is_some());
    }

    /// Cost by model carries model ids and dollars only: none of the turn's
    /// workspace, chat, repository or backend ids, no paths, no token
    /// counts. Ids are the turn's recorded model, as the desktop shows it.
    #[test]
    fn cost_by_model_carries_only_model_ids_and_cost() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let db = Database::open(&path).unwrap();
        seed(&db);
        let session = db.default_session_id_for_workspace("w1").unwrap().unwrap();
        db.upsert_turn_usage(&crate::model::TurnUsage {
            message_id: "m1".into(),
            chat_session_id: session.clone(),
            workspace_id: "w1".into(),
            repository_id: Some("r1".into()),
            backend_id: Some("private-gateway".into()),
            backend_kind: Some("custom".into()),
            harness: Some("claude_code".into()),
            model: Some("claude-opus-5-5".into()),
            effort: Some("high".into()),
            input_tokens: Some(123_456),
            output_tokens: Some(7),
            cache_read_tokens: None,
            cache_creation_tokens: None,
            subagent_tokens: None,
            cost_usd: Some(1.0),
            cost_source: Some(crate::model::CostSource::Reported),
            duration_ms: None,
            // Cost counts on the day of the turn, so date it like its message.
            created_at: db.chat_message_created_at("m1").unwrap().unwrap(),
        })
        .unwrap();

        let today = usage_summary(&path).unwrap().today;
        let models: Vec<_> = today.by_model.iter().map(|r| r.model.as_deref()).collect();
        assert_eq!(models, [Some("claude-opus-5-5"), None]);

        let wire = serde_json::to_value(&today.by_model).unwrap();
        for row in wire.as_array().unwrap() {
            let mut keys: Vec<_> = row.as_object().unwrap().keys().collect();
            keys.sort();
            assert_eq!(keys, ["cost_usd", "model"], "{row}");
        }
        let text = wire.to_string();
        for leaked in [
            &session,
            "w1",
            "r1",
            "private-gateway",
            "custom",
            "claude_code",
            "/tmp",
            "123456",
        ] {
            assert!(!text.contains(leaked), "{leaked} leaked: {text}");
        }
    }

    /// A reply from a host without the feature has no `by_model`: it still
    /// reads, as empty. A model id the reader has never seen is just a
    /// string, and a `null` model is the no-model row.
    #[test]
    fn replies_with_and_without_by_model_read() {
        let range = serde_json::json!({
            "cost_usd": 1.0, "sessions": 1, "success_rate": 1.0,
            "input_tokens": 1, "output_tokens": 1, "cache_hit_rate": 0.0,
        });
        let old: RangeUsage = serde_json::from_value(range.clone()).unwrap();
        assert!(old.by_model.is_empty());

        let mut new = range;
        new["by_model"] = serde_json::json!([
            {"model": "a-model-from-next-year", "cost_usd": 0.75},
            {"model": null, "cost_usd": 0.25},
        ]);
        let new: RangeUsage = serde_json::from_value(new).unwrap();
        assert_eq!(
            new.by_model[0].model.as_deref(),
            Some("a-model-from-next-year")
        );
        assert_eq!(new.by_model[1].model, None);
    }

    fn model(id: &str) -> AgentBackendModel {
        AgentBackendModel {
            id: id.into(),
            label: id.to_uppercase(),
            context_window_tokens: 1000,
            discovered: false,
            cyber_access: None,
        }
    }

    /// Only enabled backends; hidden and duplicate models dropped; no
    /// host details on the wire.
    #[test]
    fn model_list_projects_enabled_backends_without_host_details() {
        let mut ollama = AgentBackendConfig::builtin_ollama();
        ollama.enabled = true;
        ollama.default_model = Some("c".into());
        ollama.manual_models = vec![model("a"), model("b"), model("c")];
        ollama.discovered_models = vec![model("a"), model("d")];
        ollama.hidden_models = vec!["b".into(), "c".into()];
        let disabled = AgentBackendConfig::builtin_ollama();
        let mut disabled = disabled;
        disabled.id = "off".into();
        disabled.enabled = false;

        let all = ProviderGates {
            alternative_backends: true,
            codex: true,
            antigravity: true,
        };
        let list = model_list(
            &[AgentBackendConfig::builtin_anthropic(), ollama, disabled],
            "anthropic",
            all,
        );
        let ids: Vec<_> = list.backends.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(ids, ["anthropic", "ollama"]);
        let claude = &list.backends[0];
        assert!(claude.supports_effort && claude.models.is_empty());
        assert_eq!(claude.reasoning, "claude");
        let models: Vec<_> = list.backends[1]
            .models
            .iter()
            .map(|m| m.id.as_str())
            .collect();
        assert_eq!(models, ["a", "c", "d"]);

        let wire = serde_json::to_string(&list).unwrap();
        for leaked in ["base_url", "localhost", "auth_ref", "has_secret", "command"] {
            assert!(!wire.contains(leaked), "{leaked} leaked: {wire}");
        }
    }
    /// Each provider switch hides its backends, as in the desktop picker;
    /// Claude Code is always offered and Codex Subscription never.
    #[test]
    fn provider_switches_hide_their_backends() {
        let backend = |id: &str, kind: AgentBackendKind| {
            let mut b = AgentBackendConfig::builtin_ollama();
            b.id = id.into();
            b.kind = kind;
            b.enabled = true;
            b
        };
        let backends = [
            AgentBackendConfig::builtin_anthropic(),
            backend("ollama", AgentBackendKind::Ollama),
            backend("codex", AgentBackendKind::CodexNative),
            backend("antigravity", AgentBackendKind::Antigravity),
            backend("codex-subscription", AgentBackendKind::CodexSubscription),
        ];
        let ids = |gates| {
            model_list(&backends, "anthropic", gates)
                .backends
                .into_iter()
                .map(|b| b.id)
                .collect::<Vec<_>>()
        };
        let all = ProviderGates {
            alternative_backends: true,
            codex: true,
            antigravity: true,
        };
        assert_eq!(ids(all), ["anthropic", "ollama", "codex", "antigravity"]);
        assert_eq!(
            ids(ProviderGates {
                alternative_backends: false,
                ..all
            }),
            ["anthropic", "codex", "antigravity"]
        );
        assert_eq!(
            ids(ProviderGates {
                codex: false,
                ..all
            }),
            ["anthropic", "ollama", "antigravity"]
        );
        assert_eq!(
            ids(ProviderGates {
                antigravity: false,
                ..all
            }),
            ["anthropic", "ollama", "codex"]
        );
        assert_eq!(ids(ProviderGates::default()), ["anthropic"]);

        // The default is always a listed backend.
        let default = |gates| model_list(&backends, "ollama", gates).default_backend_id;
        assert_eq!(default(all), "ollama");
        assert_eq!(default(ProviderGates::default()), "anthropic");
    }
}
