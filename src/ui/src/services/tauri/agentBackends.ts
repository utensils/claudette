import { invoke } from "@tauri-apps/api/core";

export type AgentBackendKind =
  | "anthropic"
  | "ollama"
  | "openai_api"
  | "codex_subscription"
  | "codex_native"
  | "antigravity"
  | "grok"
  | "custom_anthropic"
  | "custom_openai"
  | "custom_acp";

export interface AgentBackendCapabilities {
  thinking: boolean;
  effort: boolean;
  fast_mode: boolean;
  one_m_context: boolean;
  tools: boolean;
  vision: boolean;
}

export interface AgentBackendModel {
  id: string;
  label: string;
  context_window_tokens: number;
  discovered: boolean;
  /** Codex only; missing when Codex didn't report it. */
  cyber_access?: ModelCyberAccess;
}

/** Access programs Codex offers for a model. Mirrors the Rust
 *  `ModelCyberAccess`; both fields can hold values this build doesn't know. */
export interface ModelCyberAccess {
  /** e.g. `standard`, `daybreakBlue`, `daybreakRed` */
  programs: string[];
  /** e.g. `available`, `enrollmentRequired`, `unavailableForModel` */
  availability?: string;
}

/**
 * Which subprocess Claudette spawns for a chat turn on this backend.
 * Mirrors the Rust `AgentBackendRuntimeHarness` enum.
 *
 *  - `claude_code` — the bundled Claude CLI (with `ANTHROPIC_BASE_URL` /
 *    gateway env when the backend isn't Anthropic itself).
 *  - `codex_app_server` — the Codex CLI's debug app-server.
 *  - `antigravity_acp` — the Antigravity CLI's ACP server (`agy acp`).
 *  - `acp` — Grok Build or a user-configured Agent Client Protocol (`agentclientprotocol.com`) stdio server.
 */
export type AgentBackendRuntimeHarness =
  | "claude_code"
  | "codex_app_server"
  | "antigravity_acp"
  | "acp";

/**
 * Wire protocol an `openai_api` endpoint is spoken to with. Mirrors the
 * Rust `AgentBackendApiProtocol` enum.
 *
 *  - `openai_responses` — `/v1/responses`, through Claudette's gateway.
 *  - `anthropic_messages` — `/v1/messages`, by Claude Code directly.
 */
export type AgentBackendApiProtocol = "openai_responses" | "anthropic_messages";

export interface AgentBackendConfig {
  id: string;
  label: string;
  kind: AgentBackendKind;
  base_url: string | null;
  enabled: boolean;
  default_model: string | null;
  manual_models: AgentBackendModel[];
  discovered_models: AgentBackendModel[];
  auth_ref: string | null;
  capabilities: AgentBackendCapabilities;
  context_window_default: number;
  model_discovery: boolean;
  has_secret: boolean;
  /** User override for which runtime harness handles this backend.
   *  `undefined` means use the kind's default — see `defaultHarnessForKind`. */
  runtime_harness?: AgentBackendRuntimeHarness | null;
  /** Model ids the user unchecked, to keep them out of the chat model
   *  picker. Empty or absent lists every model. The Rust side omits the
   *  key when the list is empty, so treat `undefined` and `[]` identically. */
  hidden_models?: string[];
  /** The user's protocol choice for the endpoint. Absent or `null` means
   *  auto-detect. Only meaningful for `openai_api`. */
  api_protocol?: AgentBackendApiProtocol | null;
  /** What the backend's last probe of the endpoint found. Read-only here:
   *  the Rust side owns it and ignores whatever the form sends back. */
  detected_api_protocol?: AgentBackendApiProtocol | null;
  /** Executable name or path for `custom_acp` backends (e.g. `gemini`, `goose`). */
  command?: string | null;
  /** Arguments passed to `command` when starting a `custom_acp` stdio server. */
  args?: string[];
}

export interface AgentBackendListResponse {
  backends: AgentBackendConfig[];
  default_backend_id: string;
  /**
   * Non-fatal diagnostics from the tolerant loader — e.g. a stored
   * backend entry whose `kind` isn't recognized by this build. The
   * entries are preserved in SQLite (so they round-trip through
   * downgrades), but the user should know they aren't active.
   * Omitted from the wire payload (i.e. `undefined` here) when
   * everything parsed cleanly — the Rust side uses
   * `skip_serializing_if = "Vec::is_empty"`, so consumers should
   * treat `undefined` and `[]` identically.
   */
  warnings?: string[];
}

export interface BackendSecretUpdate {
  backend_id: string;
  value: string | null;
}

export interface BackendStatus {
  ok: boolean;
  message: string;
  backends?: AgentBackendConfig[];
}

export function listAgentBackends(): Promise<AgentBackendListResponse> {
  return invoke("list_agent_backends");
}

export function autoDetectAgentBackends(): Promise<AgentBackendListResponse> {
  return invoke("auto_detect_agent_backends");
}

export function saveAgentBackend(
  backend: AgentBackendConfig,
): Promise<AgentBackendConfig[]> {
  return invoke("save_agent_backend", { backend });
}

export function deleteAgentBackend(
  backendId: string,
): Promise<AgentBackendConfig[]> {
  return invoke("delete_agent_backend", { backendId });
}

export function saveAgentBackendSecret(
  update: BackendSecretUpdate,
): Promise<void> {
  return invoke("save_agent_backend_secret", { update });
}

export function refreshAgentBackendModels(
  backendId: string,
): Promise<AgentBackendConfig[]> {
  return invoke("refresh_agent_backend_models", { backendId });
}

/** The Daybreak preference saved in the Codex CLI; `null` if never saved. */
export function getCodexDaybreakDefault(): Promise<boolean | null> {
  return invoke("get_codex_daybreak_default");
}

export function testAgentBackend(backendId: string): Promise<BackendStatus> {
  return invoke("test_agent_backend", { backendId });
}

export function launchCodexLogin(workspaceId?: string | null): Promise<void> {
  return invoke("launch_codex_login", { workspaceId: workspaceId ?? null });
}

export function launchAntigravityLogin(
  workspaceId?: string | null,
): Promise<void> {
  return invoke("launch_antigravity_login", {
    workspaceId: workspaceId ?? null,
  });
}

/**
 * Mirror of `AgentBackendKind::default_harness` for the frontend.
 * Keep in lockstep with `src/agent_backend.rs` — a Rust-side test
 * pins the matrix.
 */
export function defaultHarnessForKind(
  kind: AgentBackendKind,
): AgentBackendRuntimeHarness {
  switch (kind) {
    case "anthropic":
    case "custom_anthropic":
    case "codex_subscription":
    case "openai_api":
    case "custom_openai":
    case "ollama":
      return "claude_code";
    case "codex_native":
      return "codex_app_server";
    case "antigravity":
      return "antigravity_acp";
    case "grok":
    case "custom_acp":
      return "acp";
  }
}

/**
 * Mirror of `AgentBackendKind::available_harnesses`. The first entry is
 * the default. Pinning a value outside this list is rejected server-side
 * by `set_agent_backend_runtime_harness`.
 */
export function availableHarnessesForKind(
  kind: AgentBackendKind,
): AgentBackendRuntimeHarness[] {
  switch (kind) {
    case "anthropic":
    case "custom_anthropic":
    case "codex_subscription":
    case "ollama":
    case "openai_api":
    case "custom_openai":
      return ["claude_code"];
    case "codex_native":
      return ["codex_app_server"];
    case "antigravity":
      return ["antigravity_acp"];
    case "grok":
    case "custom_acp":
      return ["acp"];
  }
}

/** Effective harness for a config: persisted override when allowed,
 *  otherwise the kind's default. Matches `AgentBackendConfig::effective_harness`. */
export function effectiveHarness(
  backend: AgentBackendConfig,
): AgentBackendRuntimeHarness {
  const override = backend.runtime_harness ?? undefined;
  if (override && availableHarnessesForKind(backend.kind).includes(override)) {
    return override;
  }
  return defaultHarnessForKind(backend.kind);
}
