import type { AgentBackendConfig } from "../../services/tauri";
import { DEFAULT_OPENAI_API_LABEL } from "./backendApiProtocol";

/** The API endpoint card every install has. It can be disabled, not removed. */
export const BUILTIN_API_ENDPOINT_ID = "openai-api";

/** True for an API endpoint the user added, which can therefore be removed. */
export function isAddedApiEndpoint(backend: AgentBackendConfig): boolean {
  return backend.kind === "openai_api" && backend.id !== BUILTIN_API_ENDPOINT_ID;
}

/**
 * The Base URL to store for what was typed into the add form. A bare host
 * (`example.com/v1`) gets `https://`: without a scheme the URL cannot be
 * requested at all, and the backend could not tell which endpoint it names.
 */
export function normalizeEndpointUrl(text: string): string {
  const url = text.trim();
  if (!url) return "";
  return /^[a-z][a-z0-9+.-]*:\/\//i.test(url) ? url : `https://${url}`;
}

/** Id for a new endpoint: `endpoint-<host>`, numbered when that is taken. */
export function apiEndpointId(baseUrl: string, existingIds: readonly string[]): string {
  let host = "";
  try {
    host = new URL(baseUrl).host;
  } catch {
    host = "";
  }
  const slug =
    host
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "") || "custom";
  const baseId = `endpoint-${slug}`;
  let id = baseId;
  let suffix = 2;
  while (existingIds.includes(id)) {
    id = `${baseId}-${suffix}`;
    suffix += 1;
  }
  return id;
}

/**
 * A new API endpoint card for `baseUrl`. It is the same kind as the built-in
 * card, so it gets everything that card has: protocol detection, the model
 * checklist, its own API key. The label is the built-in one on purpose: the
 * backend replaces it with a name taken from the host on save.
 */
export function buildApiEndpointBackend(params: {
  baseUrl: string;
  existingIds: readonly string[];
}): AgentBackendConfig {
  const baseUrl = normalizeEndpointUrl(params.baseUrl);
  const id = apiEndpointId(baseUrl, params.existingIds);
  return {
    id,
    label: DEFAULT_OPENAI_API_LABEL,
    kind: "openai_api",
    base_url: baseUrl,
    enabled: true,
    default_model: null,
    manual_models: [],
    discovered_models: [],
    auth_ref: `agent-backend:${id}`,
    capabilities: {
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
  };
}

/** One card on the Models page: a single backend, or all API endpoints together. */
export type BackendCardItem =
  | { kind: "backend"; backend: AgentBackendConfig }
  | { kind: "endpoints"; endpoints: AgentBackendConfig[] };

/**
 * The cards to draw for `backends`. Every API endpoint, however many the
 * user has added, shares one card (shown as tabs inside it), placed where
 * the first of them sits in the list. The built-in endpoint leads its tabs.
 * Every other backend keeps a card of its own, in its original place.
 */
export function groupBackendCards(
  backends: readonly AgentBackendConfig[],
): BackendCardItem[] {
  const endpoints = backends.filter((backend) => backend.kind === "openai_api");
  endpoints.sort(
    (a, b) =>
      Number(b.id === BUILTIN_API_ENDPOINT_ID) - Number(a.id === BUILTIN_API_ENDPOINT_ID),
  );
  const items: BackendCardItem[] = [];
  let placed = false;
  for (const backend of backends) {
    if (backend.kind !== "openai_api") {
      items.push({ kind: "backend", backend });
    } else if (!placed) {
      items.push({ kind: "endpoints", endpoints });
      placed = true;
    }
  }
  return items;
}
