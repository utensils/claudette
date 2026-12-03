import type {
  AgentBackendApiProtocol,
  AgentBackendConfig,
} from "../../services/tauri";

/**
 * The OpenAI API card's built-in name. Committing it for a card on another
 * endpoint asks the backend for the automatic, host-derived name again
 * (see `endpoint_label.rs`), which is what clearing a custom name does.
 */
export const DEFAULT_OPENAI_API_LABEL = "OpenAI API";

/** Where the card's requests go when its Base URL is left empty. */
export const OPENAI_API_BASE_URL = "https://api.openai.com";

/**
 * True when `baseUrl` is OpenAI's own API (or unset, which defaults to
 * it). Mirrors `is_official_openai_base` in the Rust discovery module: an
 * unparseable URL counts as some other endpoint.
 */
export function isOfficialOpenAiBase(baseUrl: string | null | undefined): boolean {
  const base = baseUrl?.trim();
  if (!base) return true;
  try {
    return new URL(base).hostname.toLowerCase() === "api.openai.com";
  } catch {
    return false;
  }
}

/**
 * Whether the card offers a protocol choice: the OpenAI API card pointed at
 * an endpoint other than OpenAI itself. OpenAI's own API only speaks
 * Responses, so there is nothing to choose there.
 */
export function showsApiProtocol(backend: AgentBackendConfig): boolean {
  return backend.kind === "openai_api" && !isOfficialOpenAiBase(backend.base_url);
}

/**
 * Whether the card's Protocol field can be changed. It is locked only when
 * the Base URL explicitly names OpenAI's own API, which speaks OpenAI
 * Responses and nothing else. An empty Base URL is a card still being set
 * up, so the protocol can be picked before the URL is typed.
 */
export function protocolIsSelectable(backend: AgentBackendConfig): boolean {
  if (backend.kind !== "openai_api") return false;
  const base = backend.base_url?.trim();
  return !base || !isOfficialOpenAiBase(base);
}

/** Select value for the card's protocol field; `""` is auto-detect. */
export function apiProtocolValue(backend: AgentBackendConfig): AgentBackendApiProtocol | "" {
  return backend.api_protocol ?? "";
}

/** The `api_protocol` to store for a select value; `""` clears the choice. */
export function apiProtocolFromValue(value: string): AgentBackendApiProtocol | null {
  return value === "anthropic_messages" || value === "openai_responses" ? value : null;
}

/**
 * What auto-detect last found for this card, or `null` when the endpoint
 * has not been probed yet (a fresh card, or a base URL changed since).
 */
export function detectedApiProtocol(
  backend: AgentBackendConfig,
): AgentBackendApiProtocol | null {
  return backend.detected_api_protocol ?? null;
}
