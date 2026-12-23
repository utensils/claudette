//! Pure rules behind Models and providers / New chat defaults: reasoning
//! controls, model capabilities and normalization, backend gates, cleanup
//! and migration, API endpoints and protocols, and workspace naming.

use std::collections::{BTreeSet, HashMap, HashSet};

use claudette::agent_backend::{
    AgentBackendCapabilities, AgentBackendConfig, AgentBackendKind, AgentBackendModel,
};

use crate::backend::settings::agents::backends::{DEFAULT_OPENAI_API_LABEL, url_host_port};

pub const DEFAULT_CLAUDE_BACKEND: &str = "anthropic";
pub const DEFAULT_CLAUDE_MODEL: &str = "opus";
pub const BUILTIN_API_ENDPOINT_ID: &str = "openai-api";
pub const OPENAI_API_BASE_URL: &str = "https://api.openai.com";

// ------------------------------------------------------------ reasoning

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    Claude,
    Codex,
    Antigravity,
}

/// `reasoningVariantForModel`, from the model's backend.
pub fn variant_for(backend_id: Option<&str>, kind: Option<AgentBackendKind>) -> Variant {
    if kind == Some(AgentBackendKind::CodexNative)
        || matches!(backend_id, Some("codex" | "experimental-codex"))
    {
        Variant::Codex
    } else if kind == Some(AgentBackendKind::Antigravity) || backend_id == Some("antigravity") {
        Variant::Antigravity
    } else {
        Variant::Claude
    }
}

use crate::claude_models::{self, Effort};

pub fn is_fast_supported(model: &str) -> bool {
    claude_models::get(model).is_some_and(|m| m.fast)
}
pub fn is_effort_supported(model: &str) -> bool {
    claude_models::get(model).is_some_and(|m| m.effort != Effort::Fixed)
}

/// `getReasoningLevels`: level ids in display order.
pub fn reasoning_levels(model: &str, v: Variant) -> Vec<&'static str> {
    match v {
        Variant::Codex | Variant::Antigravity => vec!["low", "medium", "high", "xhigh"],
        Variant::Claude => {
            let all = ["auto", "low", "medium", "high", "xhigh", "max"];
            all.into_iter()
                .filter(|l| match *l {
                    "xhigh" => {
                        claude_models::get(model).is_some_and(|m| m.effort == Effort::WithXHigh)
                    }
                    "max" => is_effort_supported(model),
                    _ => true,
                })
                .collect()
        }
    }
}

/// The `chat` locale key for a level label.
pub fn level_label_key(id: &str) -> &'static str {
    match id {
        "auto" => "effort_level_auto",
        "low" => "effort_level_low",
        "medium" => "effort_level_medium",
        "high" => "effort_level_high",
        "xhigh" => "effort_level_xhigh",
        _ => "effort_level_max",
    }
}

/// `normalizeReasoningLevel`.
pub fn normalize_level(level: &str, model: &str, v: Variant) -> String {
    let trimmed = level.trim();
    let value = if trimmed.is_empty() {
        if v == Variant::Claude { "auto" } else { "high" }
    } else {
        trimmed
    };
    if v != Variant::Claude && (value == "auto" || value == "default") {
        return "high".into();
    }
    if v == Variant::Antigravity && value == "max" {
        return "xhigh".into();
    }
    if reasoning_levels(model, v).contains(&value) {
        return value.into();
    }
    if value == "max" || value == "xhigh" || v != Variant::Claude {
        return "high".into();
    }
    "auto".into()
}

/// What the picked model supports, when the registry knows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelCaps {
    pub effort: bool,
    pub fast: bool,
    pub variant: Variant,
}

/// `normalizeDefaultsForModel`: keep effort and fast mode valid.
pub fn normalize_defaults(
    model: &str,
    caps: Option<ModelCaps>,
    effort: &str,
    fast: bool,
) -> (String, bool) {
    let fast_ok = caps.map_or_else(|| is_fast_supported(model), |c| c.fast);
    let effort_ok = caps.map_or_else(|| is_effort_supported(model), |c| c.effort);
    let variant = caps.map_or(Variant::Claude, |c| c.variant);
    let fast = fast && fast_ok;
    let effort = if effort_ok {
        normalize_level(effort, model, variant)
    } else {
        "auto".into()
    };
    (effort, fast)
}

// -------------------------------------------------- gate cleanup plans

const OUTSIDE_ALT_GATE: &[&str] = &[
    "codex",
    "experimental-codex",
    "codex-subscription",
    "antigravity",
];

fn is_alt_selection(model: Option<&str>, backend: Option<&str>) -> bool {
    let b = backend
        .filter(|b| !b.is_empty())
        .unwrap_or(DEFAULT_CLAUDE_BACKEND);
    if OUTSIDE_ALT_GATE.contains(&b) {
        return false;
    }
    b != DEFAULT_CLAUDE_BACKEND || model.is_some_and(|m| claude_models::get(m).is_none())
}

/// Settings writes that move the default and the affected chat sessions
/// back to a backend that stays available (`AlternativeBackendCleanupPlan`
/// and `CodexBackendGateMigrationPlan`, applied as `applyBackendResetPlan`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResetPlan {
    pub writes: Vec<(String, String)>,
}

fn sessions(settings: &HashMap<String, String>, prefix: &str) -> HashMap<String, String> {
    settings
        .iter()
        .filter_map(|(k, v)| k.strip_prefix(prefix).map(|s| (s.to_string(), v.clone())))
        .collect()
}

/// `planAlternativeBackendDisableCleanup`.
pub fn plan_alt_disable(settings: &HashMap<String, String>) -> ResetPlan {
    let get = |k: &str| settings.get(k).map(String::as_str);
    let default_model = get("default_model");
    let reset_default = is_alt_selection(default_model, get("default_agent_backend"));
    let next_model = if reset_default || default_model.and_then(claude_models::get).is_none() {
        DEFAULT_CLAUDE_MODEL
    } else {
        default_model.unwrap_or(DEFAULT_CLAUDE_MODEL)
    };
    let models = sessions(settings, "model:");
    let providers = sessions(settings, "model_provider:");
    let ids: BTreeSet<&String> = models.keys().chain(providers.keys()).collect();
    let mut writes = Vec::new();
    if reset_default {
        writes.push(("default_model".into(), next_model.into()));
        writes.push((
            "default_agent_backend".into(),
            DEFAULT_CLAUDE_BACKEND.into(),
        ));
    }
    for id in ids {
        let model = models.get(id).map(String::as_str);
        let provider = providers.get(id).map(String::as_str);
        if is_alt_selection(model, Some(provider.unwrap_or(DEFAULT_CLAUDE_BACKEND))) {
            writes.push((format!("model:{id}"), next_model.into()));
            writes.push((
                format!("model_provider:{id}"),
                DEFAULT_CLAUDE_BACKEND.into(),
            ));
        }
    }
    ResetPlan { writes }
}

/// `planAntigravityGateDisable`.
pub fn plan_antigravity_disable(settings: &HashMap<String, String>) -> ResetPlan {
    let mut writes = Vec::new();
    if settings.get("default_agent_backend").map(String::as_str) == Some("antigravity") {
        writes.push(("default_model".into(), DEFAULT_CLAUDE_MODEL.into()));
        writes.push((
            "default_agent_backend".into(),
            DEFAULT_CLAUDE_BACKEND.into(),
        ));
    }
    let mut ids: Vec<String> = sessions(settings, "model_provider:")
        .into_iter()
        .filter(|(_, v)| v == "antigravity")
        .map(|(k, _)| k)
        .collect();
    ids.sort();
    for id in ids {
        writes.push((format!("model:{id}"), DEFAULT_CLAUDE_MODEL.into()));
        writes.push((
            format!("model_provider:{id}"),
            DEFAULT_CLAUDE_BACKEND.into(),
        ));
    }
    ResetPlan { writes }
}

fn migrates_codex(provider: &str, enable: bool) -> bool {
    if enable {
        matches!(provider, "codex-subscription" | "experimental-codex")
    } else {
        matches!(
            provider,
            "codex" | "experimental-codex" | "codex-subscription"
        )
    }
}

fn backend_models(b: &AgentBackendConfig) -> &[AgentBackendModel] {
    if b.discovered_models.is_empty() {
        &b.manual_models
    } else {
        &b.discovered_models
    }
}

/// `planCodexBackendGateMigration` + `resolveCodexBackendMigrationModel`.
pub fn plan_codex_gate(
    enable: bool,
    settings: &HashMap<String, String>,
    backends: &[AgentBackendConfig],
) -> ResetPlan {
    let to_backend = if enable {
        "codex"
    } else {
        DEFAULT_CLAUDE_BACKEND
    };
    let to_model = (!enable).then_some(DEFAULT_CLAUDE_MODEL);
    let target = backends.iter().find(|b| b.id == to_backend);
    let fallback = target.and_then(|b| {
        let models = backend_models(b);
        b.default_model
            .clone()
            .filter(|d| models.iter().any(|m| &m.id == d))
            .or_else(|| models.first().map(|m| m.id.clone()))
    });
    let models = sessions(settings, "model:");
    let mut writes = Vec::new();
    if settings
        .get("default_agent_backend")
        .is_some_and(|d| migrates_codex(d, enable))
    {
        writes.push(("default_agent_backend".into(), to_backend.into()));
        if let Some(m) = to_model {
            writes.push(("default_model".into(), m.into()));
        }
    }
    let mut ids: Vec<String> = sessions(settings, "model_provider:")
        .into_iter()
        .filter(|(_, v)| migrates_codex(v, enable))
        .map(|(k, _)| k)
        .collect();
    ids.sort();
    for id in ids {
        let model = to_model.map(str::to_string).or_else(|| {
            let candidate = models.get(&id);
            candidate
                .filter(|c| target.is_some_and(|b| backend_models(b).iter().any(|m| &&m.id == c)))
                .cloned()
                .or_else(|| fallback.clone())
        });
        if let Some(m) = model {
            writes.push((format!("model:{id}"), m));
        }
        writes.push((format!("model_provider:{id}"), to_backend.into()));
    }
    ResetPlan { writes }
}

/// `visibleProviderBackends`: the cards shown under the switches.
pub fn visible_backends(
    backends: &[AgentBackendConfig],
    alt: bool,
    codex: bool,
    antigravity: bool,
) -> Vec<AgentBackendConfig> {
    backends
        .iter()
        .filter(|b| match b.kind {
            _ if b.id == DEFAULT_CLAUDE_BACKEND => false,
            AgentBackendKind::CodexSubscription => false,
            AgentBackendKind::CodexNative => codex,
            AgentBackendKind::Antigravity => antigravity,
            _ => alt,
        })
        .cloned()
        .collect()
}

// --------------------------------------------------------- API endpoints

pub fn is_added_api_endpoint(b: &AgentBackendConfig) -> bool {
    b.kind == AgentBackendKind::OpenAiApi && b.id != BUILTIN_API_ENDPOINT_ID
}

/// `normalizeEndpointUrl`: add `https://` when no scheme was typed.
pub fn normalize_endpoint_url(text: &str) -> String {
    let url = text.trim();
    if url.is_empty() {
        return String::new();
    }
    let has_scheme = url.split_once("://").is_some_and(|(s, _)| {
        let mut c = s.chars();
        c.next().is_some_and(|f| f.is_ascii_alphabetic())
            && c.all(|ch| ch.is_ascii_alphanumeric() || "+.-".contains(ch))
    });
    if has_scheme {
        url.to_string()
    } else {
        format!("https://{url}")
    }
}

fn slug(s: &str, fallback: &str) -> String {
    let mut out = String::new();
    for ch in s.to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() { fallback.into() } else { out }
}

fn unique_id(base: String, existing: &[String]) -> String {
    let mut id = base.clone();
    let mut n = 2;
    while existing.contains(&id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

/// `apiEndpointId`: `endpoint-<host slug>`, suffixed until unique.
pub fn api_endpoint_id(base_url: &str, existing: &[String]) -> String {
    let host = url_host_port(base_url)
        .map(|(h, p)| match p {
            Some(p) => format!("{h}:{p}"),
            None => h,
        })
        .unwrap_or_default();
    unique_id(format!("endpoint-{}", slug(&host, "custom")), existing)
}

/// `buildApiEndpointBackend`.
pub fn build_api_endpoint(base_url: &str, existing: &[String]) -> AgentBackendConfig {
    let base_url = normalize_endpoint_url(base_url);
    let id = api_endpoint_id(&base_url, existing);
    AgentBackendConfig {
        auth_ref: Some(format!("agent-backend:{id}")),
        id,
        label: DEFAULT_OPENAI_API_LABEL.into(),
        kind: AgentBackendKind::OpenAiApi,
        base_url: Some(base_url),
        enabled: true,
        default_model: None,
        manual_models: Vec::new(),
        discovered_models: Vec::new(),
        capabilities: AgentBackendCapabilities {
            thinking: false,
            effort: false,
            fast_mode: false,
            one_m_context: false,
            tools: true,
            vision: true,
        },
        context_window_default: 400_000,
        model_discovery: true,
        has_secret: false,
        ..AgentBackendConfig::builtin_openai_api()
    }
}

/// One card in the list: a backend, or the single API-endpoints card.
#[derive(Debug, Clone)]
pub enum CardItem {
    Backend(Box<AgentBackendConfig>),
    Endpoints(Vec<AgentBackendConfig>),
}

/// `groupBackendCards`: every `openai_api` backend in one card, built-in first.
pub fn group_cards(backends: &[AgentBackendConfig]) -> Vec<CardItem> {
    let mut endpoints: Vec<AgentBackendConfig> = backends
        .iter()
        .filter(|b| b.kind == AgentBackendKind::OpenAiApi)
        .cloned()
        .collect();
    endpoints.sort_by_key(|b| b.id != BUILTIN_API_ENDPOINT_ID);
    let mut out = Vec::new();
    let mut placed = false;
    for b in backends {
        if b.kind != AgentBackendKind::OpenAiApi {
            out.push(CardItem::Backend(Box::new(b.clone())));
        } else if !placed {
            out.push(CardItem::Endpoints(endpoints.clone()));
            placed = true;
        }
    }
    out
}

pub use crate::views::chat::model_picker::distinct_labels;

// ---------------------------------------------------------------- ACP

/// `ACP_PRESETS`: (label, command, args).
pub const ACP_PRESETS: &[(&str, &str, &str)] = &[
    ("Gemini CLI", "gemini", "--experimental-acp"),
    ("Goose", "goose", "acp"),
    ("OpenCode", "opencode", "acp"),
];

/// `parseAcpArgs`: whitespace-separated, no shell quoting.
pub fn parse_acp_args(raw: &str) -> Vec<String> {
    raw.split_whitespace().map(str::to_string).collect()
}

/// `buildCustomAcpBackend`.
pub fn build_custom_acp(
    label: &str,
    command: &str,
    args: Vec<String>,
    existing: &[String],
) -> AgentBackendConfig {
    let label = label.trim().to_string();
    let id = unique_id(format!("acp-{}", slug(&label, "agent")), existing);
    AgentBackendConfig {
        id,
        label,
        kind: AgentBackendKind::CustomAcp,
        base_url: None,
        enabled: true,
        default_model: None,
        manual_models: Vec::new(),
        discovered_models: Vec::new(),
        auth_ref: None,
        capabilities: AgentBackendCapabilities {
            thinking: true,
            effort: true,
            fast_mode: false,
            one_m_context: false,
            tools: true,
            vision: true,
        },
        context_window_default: 200_000,
        model_discovery: true,
        has_secret: false,
        runtime_harness: None,
        hidden_models: Vec::new(),
        api_protocol: None,
        detected_api_protocol: None,
        command: Some(command.trim().to_string()),
        args,
    }
}

// ---------------------------------------------------------- card helpers

/// `isDiscoveryBackend`.
pub fn is_discovery_backend(b: &AgentBackendConfig) -> bool {
    b.model_discovery
        || matches!(
            b.kind,
            AgentBackendKind::Ollama
                | AgentBackendKind::OpenAiApi
                | AgentBackendKind::CodexNative
                | AgentBackendKind::Antigravity
                | AgentBackendKind::CustomAcp
        )
}

/// `dedupeBackendModels`.
pub fn dedupe(models: &[AgentBackendModel]) -> Vec<AgentBackendModel> {
    let mut seen = HashSet::new();
    models
        .iter()
        .filter(|m| !m.id.is_empty() && seen.insert(m.id.clone()))
        .cloned()
        .collect()
}

pub fn count_models(b: &AgentBackendConfig) -> usize {
    let all: Vec<AgentBackendModel> = b
        .discovered_models
        .iter()
        .chain(&b.manual_models)
        .cloned()
        .collect();
    dedupe(&all).len()
}

/// `updateModels`: the manual-models text field (comma separated).
pub fn manual_models_from_text(text: &str, ctx: u32) -> Vec<AgentBackendModel> {
    text.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|id| AgentBackendModel {
            id: id.into(),
            label: id.into(),
            context_window_tokens: ctx,
            discovered: false,
        })
        .collect()
}

/// `protocolIsSelectable`: an endpoint card with no URL yet or one that
/// isn't OpenAI's own API.
pub fn protocol_is_selectable(b: &AgentBackendConfig) -> bool {
    if b.kind != AgentBackendKind::OpenAiApi {
        return false;
    }
    let base = b.base_url.as_deref().map(str::trim).unwrap_or("");
    base.is_empty()
        || !crate::backend::settings::agents::backends::is_official_openai_base(Some(base))
}

/// One row of the endpoint card's model checklist (`BackendModelRow`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRow {
    pub id: String,
    pub label: String,
    pub custom: bool,
    pub is_default: bool,
    pub selected: bool,
}

/// `backendModelRows`: custom ids first, then the endpoint's own models.
pub fn model_rows(b: &AgentBackendConfig) -> Vec<ModelRow> {
    let hidden: HashSet<&str> = b.hidden_models.iter().map(String::as_str).collect();
    let discovered: HashSet<&str> = b.discovered_models.iter().map(|m| m.id.as_str()).collect();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let custom = b
        .manual_models
        .iter()
        .filter(|m| !discovered.contains(m.id.as_str()))
        .map(|m| (m, true));
    for (m, is_custom) in custom.chain(b.discovered_models.iter().map(|m| (m, false))) {
        if m.id.is_empty() || !seen.insert(m.id.clone()) {
            continue;
        }
        let is_default = b.default_model.as_deref() == Some(&m.id);
        out.push(ModelRow {
            id: m.id.clone(),
            label: if m.label.is_empty() {
                m.id.clone()
            } else {
                m.label.clone()
            },
            custom: is_custom,
            is_default,
            selected: is_default || !hidden.contains(m.id.as_str()),
        });
    }
    out
}

/// The checked rows as `(id, label)` (the curated picker list).
pub fn curated_models(b: &AgentBackendConfig) -> Vec<(String, String)> {
    model_rows(b)
        .into_iter()
        .filter(|r| r.selected)
        .map(|r| (r.id, r.label))
        .collect()
}

/// `filterModelRows`.
pub fn filter_rows(rows: &[ModelRow], query: &str, selected_only: bool) -> Vec<ModelRow> {
    let q = query.trim().to_lowercase();
    rows.iter()
        .filter(|r| {
            (!selected_only || r.selected)
                && (q.is_empty() || format!("{} {}", r.id, r.label).to_lowercase().contains(&q))
        })
        .cloned()
        .collect()
}

/// `setModelsSelected`: the `hidden_models` after (un)checking `ids`; the
/// default is never hidden.
pub fn set_models_selected(b: &AgentBackendConfig, ids: &[String], selected: bool) -> Vec<String> {
    if selected {
        return b
            .hidden_models
            .iter()
            .filter(|h| !ids.contains(h))
            .cloned()
            .collect();
    }
    let mut next = b.hidden_models.clone();
    for id in ids {
        if b.default_model.as_deref() != Some(id) && !next.contains(id) {
            next.push(id.clone());
        }
    }
    next
}

/// `addCustomModels`: new ids become custom models; every typed id is checked.
pub fn add_custom_models(b: &mut AgentBackendConfig, text: &str) {
    let mut ids: Vec<String> = Vec::new();
    for part in text.split([',', '\n']) {
        let id = part.trim();
        if !id.is_empty() && !ids.iter().any(|x| x == id) {
            ids.push(id.to_string());
        }
    }
    let known: HashSet<String> = b
        .discovered_models
        .iter()
        .chain(&b.manual_models)
        .map(|m| m.id.clone())
        .collect();
    let ctx = b.context_window_default;
    for id in ids.iter().filter(|id| !known.contains(*id)) {
        b.manual_models.push(AgentBackendModel {
            id: id.clone(),
            label: id.clone(),
            context_window_tokens: ctx,
            discovered: false,
        });
    }
    b.hidden_models = set_models_selected(b, &ids, true);
}

/// `removeCustomModel`.
pub fn remove_custom_model(b: &mut AgentBackendConfig, id: &str) {
    b.manual_models.retain(|m| m.id != id);
    b.hidden_models.retain(|h| h != id);
    if b.default_model.as_deref() == Some(id) {
        b.default_model = None;
    }
}

/// `namingModelOptionsForBackend` (Claude Code lists its own models).
pub fn naming_options(
    b: &AgentBackendConfig,
    selected: &str,
    claude_models: &[(String, String)],
) -> Vec<(String, String)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut push = |id: &str, label: &str| {
        if !id.is_empty() && seen.insert(id.to_string()) {
            let label = if label.is_empty() { id } else { label };
            out.push((id.to_string(), label.to_string()));
        }
    };
    if b.kind == AgentBackendKind::Anthropic {
        for (id, label) in claude_models {
            push(id, label);
        }
    } else if b.kind == AgentBackendKind::OpenAiApi {
        for (id, label) in curated_models(b) {
            push(&id, &label);
        }
    } else {
        for m in b.discovered_models.iter().chain(&b.manual_models) {
            push(&m.id, &m.label);
        }
    }
    let sel = selected.trim();
    if !sel.is_empty() {
        let known = b
            .discovered_models
            .iter()
            .chain(&b.manual_models)
            .find(|m| m.id == sel)
            .map(|m| m.label.clone())
            .unwrap_or_default();
        push(sel, &known);
    }
    out
}

/// The model `Auto` resolves to (`claudette::agent::default_auto_naming_model`),
/// with its label when the card knows it.
pub fn auto_naming_model(
    b: &AgentBackendConfig,
    claude_models: &[(String, String)],
) -> Option<String> {
    // Ollama reuses the session's model at runtime; the label says plain Auto.
    if b.kind == AgentBackendKind::Ollama {
        return None;
    }
    let id = claudette::agent::default_auto_naming_model(b, None)?;
    let label = claude_models
        .iter()
        .find(|(m, _)| *m == id)
        .map(|(_, l)| l.clone())
        .or_else(|| {
            b.discovered_models
                .iter()
                .chain(&b.manual_models)
                .find(|m| m.id == id && !m.label.is_empty())
                .map(|m| m.label.clone())
        });
    Some(label.unwrap_or(id))
}

#[cfg(test)]
#[path = "models_logic_tests.rs"]
mod tests;
