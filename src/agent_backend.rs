use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentBackendKind {
    Anthropic,
    Ollama,
    #[serde(rename = "openai_api")]
    OpenAiApi,
    CodexSubscription,
    CodexNative,
    Antigravity,
    Grok,
    CustomAnthropic,
    #[serde(rename = "custom_openai")]
    CustomOpenAi,
    #[serde(rename = "custom_acp")]
    CustomAcp,
}

impl AgentBackendKind {
    pub fn is_anthropic_compatible(self) -> bool {
        matches!(self, Self::Anthropic | Self::Ollama | Self::CustomAnthropic)
    }

    pub fn needs_gateway(self) -> bool {
        matches!(
            self,
            Self::OpenAiApi | Self::CodexSubscription | Self::CustomOpenAi
        )
    }

    /// The harness chosen for this kind when the backend config does
    /// not pin an explicit `runtime_harness`. Every kind currently maps
    /// to a single sanctioned harness (see `available_harnesses`); the
    /// `runtime_harness` override is retained for forward compatibility.
    pub fn default_harness(self) -> AgentBackendRuntimeHarness {
        match self {
            // Anthropic-compatible backends and local model runtimes
            // (Ollama) run through the Claude CLI, which inherits the
            // parent process's auth or a gateway-provided base URL.
            Self::Anthropic
            | Self::CustomAnthropic
            | Self::CodexSubscription
            | Self::Ollama
            | Self::OpenAiApi
            | Self::CustomOpenAi => AgentBackendRuntimeHarness::ClaudeCode,
            Self::CodexNative => AgentBackendRuntimeHarness::CodexAppServer,
            Self::Antigravity => AgentBackendRuntimeHarness::AntigravityAcp,
            Self::Grok | Self::CustomAcp => AgentBackendRuntimeHarness::Acp,
        }
    }

    /// The harnesses the user is allowed to pick for a backend of this
    /// kind. The first entry is the default. Pinning a value not in
    /// this list is rejected by the resolver as defense-in-depth.
    pub fn available_harnesses(self) -> &'static [AgentBackendRuntimeHarness] {
        match self {
            Self::Anthropic
            | Self::CustomAnthropic
            | Self::CodexSubscription
            | Self::Ollama
            | Self::OpenAiApi
            | Self::CustomOpenAi => &[AgentBackendRuntimeHarness::ClaudeCode],
            Self::CodexNative => &[AgentBackendRuntimeHarness::CodexAppServer],
            Self::Antigravity => &[AgentBackendRuntimeHarness::AntigravityAcp],
            Self::Grok | Self::CustomAcp => &[AgentBackendRuntimeHarness::Acp],
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentBackendRuntimeHarness {
    #[default]
    ClaudeCode,
    CodexAppServer,
    AntigravityAcp,
    Acp,
}

/// The wire protocol an HTTP endpoint is spoken to with. Only meaningful
/// for [`AgentBackendKind::OpenAiApi`], whose card can be pointed at any
/// compatible endpoint: some implement OpenAI's Responses API, others
/// expose Anthropic's Messages API (often for every model they serve),
/// which Claude Code speaks natively.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentBackendApiProtocol {
    /// `POST /v1/responses`, reached through Claudette's translating gateway.
    #[serde(rename = "openai_responses")]
    OpenAiResponses,
    /// `POST /v1/messages`, reached by Claude Code directly.
    AnthropicMessages,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentBackendCapabilities {
    pub thinking: bool,
    pub effort: bool,
    pub fast_mode: bool,
    pub one_m_context: bool,
    pub tools: bool,
    pub vision: bool,
}

impl AgentBackendCapabilities {
    pub fn claude() -> Self {
        Self {
            thinking: true,
            effort: true,
            fast_mode: true,
            one_m_context: true,
            tools: true,
            vision: true,
        }
    }

    pub fn gateway() -> Self {
        Self {
            thinking: false,
            effort: false,
            fast_mode: false,
            one_m_context: false,
            tools: true,
            vision: true,
        }
    }

    pub fn codex_native() -> Self {
        Self {
            thinking: true,
            effort: true,
            fast_mode: true,
            one_m_context: false,
            tools: true,
            vision: false,
        }
    }

    pub fn antigravity() -> Self {
        Self {
            thinking: true,
            effort: true,
            fast_mode: false,
            one_m_context: true,
            tools: true,
            vision: true,
        }
    }

    pub fn acp() -> Self {
        Self {
            thinking: true,
            effort: true,
            fast_mode: false,
            one_m_context: false,
            tools: true,
            vision: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentBackendModel {
    pub id: String,
    pub label: String,
    pub context_window_tokens: u32,
    pub discovered: bool,
    /// Access programs Codex offers for this model. `None` for other
    /// backends, and when Codex didn't report them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cyber_access: Option<crate::agent::cyber_access::ModelCyberAccess>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentBackendConfig {
    pub id: String,
    pub label: String,
    pub kind: AgentBackendKind,
    pub base_url: Option<String>,
    pub enabled: bool,
    pub default_model: Option<String>,
    pub manual_models: Vec<AgentBackendModel>,
    pub discovered_models: Vec<AgentBackendModel>,
    pub auth_ref: Option<String>,
    pub capabilities: AgentBackendCapabilities,
    pub context_window_default: u32,
    pub model_discovery: bool,
    pub has_secret: bool,
    /// User override for which runtime harness handles this backend.
    /// `None` means use [`AgentBackendKind::default_harness`]. Persisted
    /// as JSON inside `app_settings`; the `serde(default)` keeps older
    /// configs forward-compatible without a migration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_harness: Option<AgentBackendRuntimeHarness>,
    /// Model ids the user unchecked in Settings, to keep them out of the
    /// chat model picker. Empty lists every model, and a model the backend
    /// starts reporting later is listed until it is unchecked too. Only the
    /// picker reads this; model resolution still accepts any id the backend
    /// reports, so an endpoint with hundreds of models can be narrowed
    /// without making the rest unusable. `serde(default)` keeps configs
    /// written by older builds loading without a migration.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden_models: Vec<String>,
    /// The user's protocol choice for this endpoint. `None` means
    /// auto-detect, which falls back to [`Self::detected_api_protocol`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_protocol: Option<AgentBackendApiProtocol>,
    /// What the last probe of the endpoint found. Owned by the backend:
    /// a value arriving from the frontend is never trusted, and a base
    /// URL change discards it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detected_api_protocol: Option<AgentBackendApiProtocol>,
    /// Executable name or path for `custom_acp` backends (e.g. `gemini`, `goose`, `opencode`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Arguments passed to `command` when launching a `custom_acp` stdio server
    /// (e.g. `["--experimental-acp"]` or `["acp"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
}

impl AgentBackendConfig {
    /// Effective harness for this config: the persisted override when
    /// set and allowed for the kind, otherwise the kind's default.
    /// Defense-in-depth: a value that escapes `available_harnesses`
    /// (corrupted store, hand-edited DB, downgrade) is treated as
    /// absent so the resolver never dispatches to a harness the kind
    /// can't actually use.
    pub fn effective_harness(&self) -> AgentBackendRuntimeHarness {
        match self.runtime_harness {
            Some(harness) if self.kind.available_harnesses().contains(&harness) => harness,
            _ => self.kind.default_harness(),
        }
    }
}

impl AgentBackendConfig {
    /// The protocol this backend's endpoint is spoken to with: the user's
    /// choice, else what detection found, else OpenAI Responses (the only
    /// protocol the card spoke before detection existed). Always
    /// `OpenAiResponses` for kinds other than `OpenAiApi`, which have no
    /// such choice.
    pub fn effective_api_protocol(&self) -> AgentBackendApiProtocol {
        if self.kind != AgentBackendKind::OpenAiApi {
            return AgentBackendApiProtocol::OpenAiResponses;
        }
        self.api_protocol
            .or(self.detected_api_protocol)
            .unwrap_or(AgentBackendApiProtocol::OpenAiResponses)
    }
}

impl AgentBackendConfig {
    pub fn builtin_anthropic() -> Self {
        Self {
            id: "anthropic".to_string(),
            label: "Claude Code".to_string(),
            kind: AgentBackendKind::Anthropic,
            base_url: None,
            enabled: true,
            default_model: Some("opus".to_string()),
            manual_models: Vec::new(),
            discovered_models: Vec::new(),
            auth_ref: None,
            capabilities: AgentBackendCapabilities::claude(),
            context_window_default: 200_000,
            model_discovery: false,
            has_secret: false,
            runtime_harness: None,
            hidden_models: Vec::new(),
            api_protocol: None,
            detected_api_protocol: None,
            command: None,
            args: Vec::new(),
        }
    }

    pub fn builtin_ollama() -> Self {
        Self {
            id: "ollama".to_string(),
            label: "Ollama".to_string(),
            kind: AgentBackendKind::Ollama,
            base_url: Some("http://localhost:11434".to_string()),
            enabled: false,
            default_model: None,
            manual_models: Vec::new(),
            discovered_models: Vec::new(),
            auth_ref: Some("agent-backend:ollama".to_string()),
            capabilities: AgentBackendCapabilities {
                thinking: true,
                effort: false,
                fast_mode: false,
                one_m_context: false,
                tools: true,
                vision: true,
            },
            context_window_default: 64_000,
            model_discovery: true,
            has_secret: false,
            runtime_harness: None,
            hidden_models: Vec::new(),
            api_protocol: None,
            detected_api_protocol: None,
            command: None,
            args: Vec::new(),
        }
    }

    pub fn builtin_openai_api() -> Self {
        Self {
            id: "openai-api".to_string(),
            label: "OpenAI API".to_string(),
            kind: AgentBackendKind::OpenAiApi,
            base_url: Some("https://api.openai.com".to_string()),
            enabled: false,
            default_model: None,
            manual_models: Vec::new(),
            discovered_models: Vec::new(),
            auth_ref: Some("agent-backend:openai-api".to_string()),
            capabilities: AgentBackendCapabilities::gateway(),
            context_window_default: 400_000,
            model_discovery: true,
            has_secret: false,
            runtime_harness: None,
            hidden_models: Vec::new(),
            api_protocol: None,
            detected_api_protocol: None,
            command: None,
            args: Vec::new(),
        }
    }

    pub fn builtin_codex_subscription() -> Self {
        Self {
            id: "codex-subscription".to_string(),
            label: "Codex".to_string(),
            kind: AgentBackendKind::CodexSubscription,
            base_url: None,
            enabled: false,
            default_model: None,
            manual_models: Vec::new(),
            discovered_models: Vec::new(),
            auth_ref: Some("codex-cli".to_string()),
            capabilities: AgentBackendCapabilities::gateway(),
            context_window_default: 400_000,
            model_discovery: true,
            has_secret: false,
            runtime_harness: None,
            hidden_models: Vec::new(),
            api_protocol: None,
            detected_api_protocol: None,
            command: None,
            args: Vec::new(),
        }
    }

    pub fn builtin_codex_native() -> Self {
        Self {
            id: "codex".to_string(),
            label: "Codex".to_string(),
            kind: AgentBackendKind::CodexNative,
            base_url: None,
            enabled: true,
            // Fallbacks until app-server `model/list` returns the account's
            // catalog. Keep GPT-6.2 Sol as the default while access to 6.3
            // Astra rolls out. Context windows follow the Codex CLI catalog's
            // per-session defaults (500K for Sol, 272K for Astra and Luna).
            default_model: Some("gpt-6.2-sol".to_string()),
            manual_models: vec![
                AgentBackendModel {
                    id: "gpt-6.2-sol".to_string(),
                    label: "GPT-6.2 Sol".to_string(),
                    context_window_tokens: 500_000,
                    discovered: false,
                    cyber_access: None,
                },
                AgentBackendModel {
                    id: "gpt-6.3-astra".to_string(),
                    label: "GPT-6.3 Astra".to_string(),
                    context_window_tokens: 272_000,
                    discovered: false,
                    cyber_access: None,
                },
                AgentBackendModel {
                    id: "gpt-6.2-astra".to_string(),
                    label: "GPT-6.2 Astra".to_string(),
                    context_window_tokens: 272_000,
                    discovered: false,
                    cyber_access: None,
                },
                AgentBackendModel {
                    id: "gpt-6-luna".to_string(),
                    label: "GPT-6 Luna".to_string(),
                    context_window_tokens: 272_000,
                    discovered: false,
                    cyber_access: None,
                },
            ],
            discovered_models: Vec::new(),
            auth_ref: Some("codex-cli".to_string()),
            capabilities: AgentBackendCapabilities::codex_native(),
            context_window_default: 272_000,
            model_discovery: true,
            has_secret: false,
            runtime_harness: None,
            hidden_models: Vec::new(),
            api_protocol: None,
            detected_api_protocol: None,
            command: None,
            args: Vec::new(),
        }
    }

    pub fn builtin_grok() -> Self {
        // Grok Build uses "default" for Auto. The
        // account's actual catalog replaces this seed on successful discovery.
        Self {
            id: "grok".to_string(),
            label: "Grok Build".to_string(),
            kind: AgentBackendKind::Grok,
            base_url: None,
            enabled: false,
            default_model: Some("default".to_string()),
            manual_models: vec![AgentBackendModel {
                id: "default".to_string(),
                label: "Auto".to_string(),
                context_window_tokens: 200_000,
                discovered: false,
                cyber_access: None,
            }],
            discovered_models: Vec::new(),
            auth_ref: Some("grok-cli".to_string()),
            capabilities: AgentBackendCapabilities {
                effort: false,
                ..AgentBackendCapabilities::acp()
            },
            context_window_default: 200_000,
            model_discovery: true,
            has_secret: false,
            runtime_harness: None,
            hidden_models: Vec::new(),
            api_protocol: None,
            detected_api_protocol: None,
            command: None,
            args: Vec::new(),
        }
    }

    pub fn builtin_antigravity() -> Self {
        Self {
            id: "antigravity".to_string(),
            label: "Antigravity".to_string(),
            kind: AgentBackendKind::Antigravity,
            base_url: None,
            enabled: false,
            default_model: Some("gemini-4-neon".to_string()),
            manual_models: vec![
                AgentBackendModel {
                    id: "gemini-4-neon".to_string(),
                    label: "Gemini 4 Neon".to_string(),
                    context_window_tokens: 1_048_576,
                    discovered: false,
                    cyber_access: None,
                },
                AgentBackendModel {
                    id: "gemini-4-argon".to_string(),
                    label: "Gemini 4 Argon".to_string(),
                    context_window_tokens: 1_048_576,
                    discovered: false,
                    cyber_access: None,
                },
                AgentBackendModel {
                    id: "gemini-3.8-flash".to_string(),
                    label: "Gemini 3.8 Flash".to_string(),
                    context_window_tokens: 1_048_576,
                    discovered: false,
                    cyber_access: None,
                },
            ],
            discovered_models: Vec::new(),
            auth_ref: Some("antigravity-cli".to_string()),
            capabilities: AgentBackendCapabilities::antigravity(),
            context_window_default: 1_048_576,
            model_discovery: true,
            has_secret: false,
            runtime_harness: None,
            hidden_models: Vec::new(),
            api_protocol: None,
            detected_api_protocol: None,
            command: None,
            args: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentBackendRuntime {
    pub backend_id: Option<String>,
    #[serde(default)]
    pub harness: AgentBackendRuntimeHarness,
    pub env: Vec<(String, String)>,
    pub hash: String,
    /// Executable name or path for [`AgentBackendRuntimeHarness::Acp`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp_command: Option<String>,
    /// Arguments for [`AgentBackendRuntimeHarness::Acp`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acp_args: Vec<String>,
    /// Stdio handshake selected by the resolver, independent of the display label.
    #[serde(default, skip_serializing_if = "crate::agent::AcpDialect::is_generic")]
    pub acp_dialect: crate::agent::AcpDialect,
    /// Display label for [`AgentBackendRuntimeHarness::Acp`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp_label: Option<String>,
    /// `CLAUDE_CONFIG_DIR` of the Claude account the workspace runs as
    /// (see [`crate::claude_accounts`]). `None` is the system login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_config_dir: Option<std::path::PathBuf>,
    /// Access programs Codex offers for the model this runtime runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cyber_access: Option<crate::agent::cyber_access::ModelCyberAccess>,
    /// Access program to send with each Codex turn; `None` lets the server
    /// decide. Not part of `hash`: it can change without a respawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cyber_access_program: Option<String>,
}

impl AgentBackendRuntime {
    pub fn apply_to_command(&self, cmd: &mut tokio::process::Command) {
        if let Some(dir) = &self.claude_config_dir {
            crate::claude_accounts::apply_config_dir_to_command(cmd, dir);
        }
        if self.env.is_empty() {
            return;
        }
        for key in [
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_MODEL",
            "ANTHROPIC_CUSTOM_MODEL_OPTION",
            "ANTHROPIC_CUSTOM_MODEL_OPTION_NAME",
            "ANTHROPIC_CUSTOM_MODEL_OPTION_DESCRIPTION",
            "CLAUDE_CODE_SUBAGENT_MODEL",
            "CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY",
        ] {
            cmd.env_remove(key);
        }
        for (key, value) in &self.env {
            cmd.env(key, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_codex_builtin_uses_app_server_harness_shape() {
        let backend = AgentBackendConfig::builtin_codex_native();

        assert_eq!(backend.id, "codex");
        assert_eq!(backend.label, "Codex");
        assert_eq!(backend.kind, AgentBackendKind::CodexNative);
        assert!(backend.enabled);
        assert!(!backend.kind.needs_gateway());
        assert!(!backend.kind.is_anthropic_compatible());
        assert!(backend.model_discovery);
        assert!(backend.capabilities.thinking);
        assert!(backend.capabilities.effort);
        assert!(backend.capabilities.fast_mode);
        assert!(!backend.capabilities.vision);
        assert_eq!(backend.context_window_default, 272_000);
        assert!(!backend.manual_models.is_empty());
        assert_eq!(
            backend
                .manual_models
                .iter()
                .map(|model| (model.id.as_str(), model.context_window_tokens))
                .collect::<Vec<_>>(),
            vec![
                ("gpt-6.2-sol", 500_000),
                ("gpt-6.3-astra", 272_000),
                ("gpt-6.2-astra", 272_000),
                ("gpt-6-luna", 272_000),
            ],
        );
        // The seeded default must be one of the seeded fallbacks, so a fresh
        // install resolves a model before discovery has run.
        let default_model = backend
            .default_model
            .as_deref()
            .expect("codex seeds a default");
        assert_eq!(default_model, "gpt-6.2-sol");
        assert!(
            backend
                .manual_models
                .iter()
                .any(|model| model.id == default_model),
            "default `{default_model}` must appear in manual_models",
        );
    }

    #[test]
    fn runtime_defaults_to_claude_code_harness() {
        let runtime = AgentBackendRuntime::default();

        assert_eq!(runtime.harness, AgentBackendRuntimeHarness::ClaudeCode);
        assert_eq!(runtime.backend_id, None);
        assert!(runtime.env.is_empty());
    }

    #[test]
    fn runtime_harness_defaults_per_kind() {
        // Every Anthropic-compatible / local-runtime kind defaults to the
        // Claude CLI; only Codex Native rides its own app-server harness.
        let cases = [
            (
                AgentBackendKind::Anthropic,
                AgentBackendRuntimeHarness::ClaudeCode,
            ),
            (
                AgentBackendKind::Ollama,
                AgentBackendRuntimeHarness::ClaudeCode,
            ),
            (
                AgentBackendKind::OpenAiApi,
                AgentBackendRuntimeHarness::ClaudeCode,
            ),
            (
                AgentBackendKind::CodexSubscription,
                AgentBackendRuntimeHarness::ClaudeCode,
            ),
            (
                AgentBackendKind::CodexNative,
                AgentBackendRuntimeHarness::CodexAppServer,
            ),
            (
                AgentBackendKind::Antigravity,
                AgentBackendRuntimeHarness::AntigravityAcp,
            ),
            (
                AgentBackendKind::CustomAnthropic,
                AgentBackendRuntimeHarness::ClaudeCode,
            ),
            (
                AgentBackendKind::CustomOpenAi,
                AgentBackendRuntimeHarness::ClaudeCode,
            ),
            (AgentBackendKind::Grok, AgentBackendRuntimeHarness::Acp),
            (AgentBackendKind::CustomAcp, AgentBackendRuntimeHarness::Acp),
        ];
        for (kind, expected) in cases {
            assert_eq!(
                kind.default_harness(),
                expected,
                "{kind:?}::default_harness() should be {expected:?}",
            );
            assert!(
                kind.available_harnesses().contains(&expected),
                "{kind:?}::available_harnesses() must include the default {expected:?}",
            );
        }
    }

    #[test]
    fn anthropic_kind_only_allows_claude_code_harness() {
        // Guard against accidental Pi opt-in for Claude subscription
        // users — Pi must never route the user's OAuth tokens.
        for kind in [
            AgentBackendKind::Anthropic,
            AgentBackendKind::CustomAnthropic,
            AgentBackendKind::CodexSubscription,
        ] {
            let harnesses = kind.available_harnesses();
            assert_eq!(
                harnesses,
                &[AgentBackendRuntimeHarness::ClaudeCode],
                "{kind:?} must lock to ClaudeCode-only",
            );
        }
    }

    #[test]
    fn effective_harness_returns_kind_default_when_override_absent() {
        let backend = AgentBackendConfig::builtin_ollama();
        assert_eq!(backend.runtime_harness, None);
        assert_eq!(
            backend.effective_harness(),
            AgentBackendRuntimeHarness::ClaudeCode
        );
    }

    #[test]
    fn effective_harness_honors_allowed_override() {
        let mut backend = AgentBackendConfig::builtin_ollama();
        backend.runtime_harness = Some(AgentBackendRuntimeHarness::ClaudeCode);
        assert_eq!(
            backend.effective_harness(),
            AgentBackendRuntimeHarness::ClaudeCode,
        );
    }

    #[test]
    fn effective_harness_ignores_override_not_in_available_set() {
        // A hand-edited / downgraded config could pin a harness the
        // kind no longer permits. The resolver must fall back to the
        // safe default rather than dispatch into a forbidden harness.
        // Anthropic only sanctions ClaudeCode, so a CodexAppServer
        // override must be ignored.
        let mut backend = AgentBackendConfig::builtin_anthropic();
        backend.runtime_harness = Some(AgentBackendRuntimeHarness::CodexAppServer);
        assert_eq!(
            backend.effective_harness(),
            AgentBackendRuntimeHarness::ClaudeCode,
        );
    }

    /// Single source of truth for the per-kind harness matrix. Both
    /// Rust (this file) and TypeScript (`src/ui/.../modelRegistry.ts`,
    /// `services/tauri/agentBackends.ts`) mirror the same data, and
    /// drift between them silently lets the UI claim a dispatch path
    /// the resolver doesn't actually take. The fixture is checked at
    /// test time from both sides — see `harnessMatrix.test.ts` on the
    /// TS side.
    const MATRIX_FIXTURE: &str = include_str!("agent_backend_matrix.json");

    fn harness_serde_name(harness: AgentBackendRuntimeHarness) -> &'static str {
        match harness {
            AgentBackendRuntimeHarness::ClaudeCode => "claude_code",
            AgentBackendRuntimeHarness::CodexAppServer => "codex_app_server",
            AgentBackendRuntimeHarness::AntigravityAcp => "antigravity_acp",
            AgentBackendRuntimeHarness::Acp => "acp",
        }
    }

    fn kind_serde_name(kind: AgentBackendKind) -> &'static str {
        match kind {
            AgentBackendKind::Anthropic => "anthropic",
            AgentBackendKind::Ollama => "ollama",
            AgentBackendKind::OpenAiApi => "openai_api",
            AgentBackendKind::CodexSubscription => "codex_subscription",
            AgentBackendKind::CodexNative => "codex_native",
            AgentBackendKind::Antigravity => "antigravity",
            AgentBackendKind::CustomAnthropic => "custom_anthropic",
            AgentBackendKind::CustomOpenAi => "custom_openai",
            AgentBackendKind::Grok => "grok",
            AgentBackendKind::CustomAcp => "custom_acp",
        }
    }

    #[test]
    fn matrix_matches_fixture() {
        let fixture: serde_json::Value =
            serde_json::from_str(MATRIX_FIXTURE).expect("matrix fixture is valid JSON");
        let kinds = fixture
            .get("kinds")
            .and_then(|v| v.as_object())
            .expect("fixture has a `kinds` object");

        let all_rust_kinds = [
            AgentBackendKind::Anthropic,
            AgentBackendKind::Ollama,
            AgentBackendKind::OpenAiApi,
            AgentBackendKind::CodexSubscription,
            AgentBackendKind::CodexNative,
            AgentBackendKind::Antigravity,
            AgentBackendKind::CustomAnthropic,
            AgentBackendKind::CustomOpenAi,
            AgentBackendKind::Grok,
            AgentBackendKind::CustomAcp,
        ];

        // Fixture must list exactly the variants Rust knows about — no
        // ghost entries that the resolver can't honor, no missing entries
        // that the UI couldn't render.
        let rust_kind_names: std::collections::BTreeSet<&str> = all_rust_kinds
            .iter()
            .copied()
            .map(kind_serde_name)
            .collect();
        let fixture_kind_names: std::collections::BTreeSet<&str> =
            kinds.keys().map(String::as_str).collect();
        assert_eq!(
            rust_kind_names, fixture_kind_names,
            "AgentBackendKind variants and fixture `kinds` keys must match"
        );

        for kind in all_rust_kinds {
            let name = kind_serde_name(kind);
            let entry = kinds
                .get(name)
                .and_then(|v| v.as_object())
                .unwrap_or_else(|| panic!("fixture missing entry for `{name}`"));

            let fixture_default = entry
                .get("default")
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| panic!("fixture entry `{name}` missing `default` string"));
            assert_eq!(
                fixture_default,
                harness_serde_name(kind.default_harness()),
                "default_harness mismatch for `{name}`",
            );

            let fixture_available: Vec<&str> = entry
                .get("available")
                .and_then(|v| v.as_array())
                .unwrap_or_else(|| panic!("fixture entry `{name}` missing `available` array"))
                .iter()
                .map(|v| {
                    v.as_str().unwrap_or_else(|| {
                        panic!("fixture `{name}.available` must be strings only")
                    })
                })
                .collect();
            let rust_available: Vec<&str> = kind
                .available_harnesses()
                .iter()
                .copied()
                .map(harness_serde_name)
                .collect();
            assert_eq!(
                fixture_available, rust_available,
                "available_harnesses mismatch for `{name}` (order is significant — first entry is the default)",
            );

            // Sanity check: the fixture's own internal invariant.
            assert_eq!(
                fixture_available.first().copied(),
                Some(fixture_default),
                "fixture entry `{name}`: first available must equal default",
            );
        }
    }

    #[test]
    fn every_builtin_starts_with_no_runtime_harness_override() {
        // Builtin constructors must seed `runtime_harness: None` so the
        // resolver falls through to `kind.default_harness()`. A
        // construction-time pin would silently override the per-kind
        // default and stick around after the user changes their
        // harness preference in Settings.
        let builtins = [
            AgentBackendConfig::builtin_anthropic(),
            AgentBackendConfig::builtin_ollama(),
            AgentBackendConfig::builtin_openai_api(),
            AgentBackendConfig::builtin_codex_subscription(),
            AgentBackendConfig::builtin_codex_native(),
            AgentBackendConfig::builtin_antigravity(),
            AgentBackendConfig::builtin_grok(),
        ];
        for backend in builtins {
            assert!(
                backend.runtime_harness.is_none(),
                "{:?} should not pin a runtime_harness",
                backend.kind,
            );
        }
    }

    #[test]
    fn hidden_models_round_trip_and_default_to_empty_for_older_configs() {
        // A config written before `hidden_models` existed has no such key.
        let mut stored = serde_json::to_value(AgentBackendConfig::builtin_openai_api()).unwrap();
        assert!(
            stored.get("hidden_models").is_none(),
            "an empty list must not be written, so older builds see an unchanged shape",
        );
        let loaded: AgentBackendConfig = serde_json::from_value(stored.clone()).unwrap();
        assert!(loaded.hidden_models.is_empty());

        stored["hidden_models"] = serde_json::json!(["deepseek-chat", "kimi-k2"]);
        let loaded: AgentBackendConfig = serde_json::from_value(stored).unwrap();
        assert_eq!(loaded.hidden_models, vec!["deepseek-chat", "kimi-k2"]);
        let saved = serde_json::to_value(&loaded).unwrap();
        assert_eq!(
            saved["hidden_models"],
            serde_json::json!(["deepseek-chat", "kimi-k2"])
        );
    }

    #[test]
    fn api_protocol_defaults_to_responses_and_prefers_the_users_choice() {
        use AgentBackendApiProtocol::{AnthropicMessages, OpenAiResponses};

        // A config written before these fields existed has neither key,
        // and keeps the one protocol the card spoke then.
        let stored = serde_json::to_value(AgentBackendConfig::builtin_openai_api()).unwrap();
        assert!(stored.get("api_protocol").is_none());
        assert!(stored.get("detected_api_protocol").is_none());
        let mut backend: AgentBackendConfig = serde_json::from_value(stored).unwrap();
        assert_eq!(backend.effective_api_protocol(), OpenAiResponses);

        backend.detected_api_protocol = Some(AnthropicMessages);
        assert_eq!(backend.effective_api_protocol(), AnthropicMessages);

        // The user's choice beats detection, in both directions.
        backend.api_protocol = Some(OpenAiResponses);
        assert_eq!(backend.effective_api_protocol(), OpenAiResponses);
        backend.detected_api_protocol = Some(OpenAiResponses);
        backend.api_protocol = Some(AnthropicMessages);
        assert_eq!(backend.effective_api_protocol(), AnthropicMessages);

        let saved = serde_json::to_value(&backend).unwrap();
        assert_eq!(saved["api_protocol"], "anthropic_messages");
        assert_eq!(saved["detected_api_protocol"], "openai_responses");

        // Other kinds have no protocol choice, whatever a stored blob says.
        let mut ollama = AgentBackendConfig::builtin_ollama();
        ollama.api_protocol = Some(AnthropicMessages);
        assert_eq!(ollama.effective_api_protocol(), OpenAiResponses);
    }

    #[test]
    fn builtin_antigravity_uses_acp_harness_shape() {
        let backend = AgentBackendConfig::builtin_antigravity();

        assert_eq!(backend.id, "antigravity");
        assert_eq!(backend.label, "Antigravity");
        assert_eq!(backend.kind, AgentBackendKind::Antigravity);
        assert_eq!(
            backend.effective_harness(),
            AgentBackendRuntimeHarness::AntigravityAcp
        );
        assert!(!backend.enabled);
        assert!(!backend.kind.needs_gateway());
        assert!(!backend.kind.is_anthropic_compatible());
        assert!(backend.model_discovery);
        assert!(backend.capabilities.thinking);
        assert!(backend.capabilities.effort);
        assert!(backend.capabilities.vision);
        assert!(!backend.capabilities.fast_mode);
        assert_eq!(backend.context_window_default, 1_048_576);
        let default_model = backend
            .default_model
            .as_deref()
            .expect("antigravity seeds a default");
        assert!(
            backend
                .manual_models
                .iter()
                .any(|model| model.id == default_model),
            "default `{default_model}` must appear in manual_models",
        );
    }

    #[test]
    fn agent_backend_runtime_default_is_empty() {
        let runtime = AgentBackendRuntime::default();
        assert_eq!(runtime.harness, AgentBackendRuntimeHarness::ClaudeCode);
        assert!(runtime.backend_id.is_none());
        assert!(runtime.env.is_empty());
        assert_eq!(runtime.hash, "");
    }
}
