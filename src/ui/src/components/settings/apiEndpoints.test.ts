import { describe, expect, it } from "vitest";
import type { AgentBackendConfig } from "../../services/tauri";
import {
  BUILTIN_API_ENDPOINT_ID,
  apiEndpointId,
  buildApiEndpointBackend,
  groupBackendCards,
  isAddedApiEndpoint,
  normalizeEndpointUrl,
} from "./apiEndpoints";

function backend(overrides: Partial<AgentBackendConfig> = {}): AgentBackendConfig {
  return {
    id: BUILTIN_API_ENDPOINT_ID,
    label: "OpenAI API",
    kind: "openai_api",
    base_url: "https://api.openai.com",
    enabled: true,
    default_model: null,
    manual_models: [],
    discovered_models: [],
    auth_ref: null,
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
    ...overrides,
  };
}

describe("isAddedApiEndpoint", () => {
  it("is true only for API endpoints other than the built-in one", () => {
    expect(isAddedApiEndpoint(backend())).toBe(false);
    expect(isAddedApiEndpoint(backend({ id: "endpoint-example-com" }))).toBe(true);
    expect(isAddedApiEndpoint(backend({ id: "acp-goose", kind: "custom_acp" }))).toBe(false);
    expect(isAddedApiEndpoint(backend({ id: "ollama", kind: "ollama" }))).toBe(false);
  });
});

describe("normalizeEndpointUrl", () => {
  it("adds https:// to a bare host and leaves a full URL alone", () => {
    expect(normalizeEndpointUrl("  example.com/v1 ")).toBe("https://example.com/v1");
    expect(normalizeEndpointUrl("https://example.com/v1")).toBe("https://example.com/v1");
    expect(normalizeEndpointUrl("http://localhost:4000")).toBe("http://localhost:4000");
    expect(normalizeEndpointUrl("   ")).toBe("");
  });
});

describe("apiEndpointId", () => {
  it("derives the id from the host and numbers repeats", () => {
    expect(apiEndpointId("https://openrouter.ai/api/v1", [])).toBe("endpoint-openrouter-ai");
    expect(apiEndpointId("http://localhost:4000/v1", [])).toBe("endpoint-localhost-4000");
    expect(apiEndpointId("https://openrouter.ai/api/v1", ["endpoint-openrouter-ai"])).toBe(
      "endpoint-openrouter-ai-2",
    );
    expect(
      apiEndpointId("https://openrouter.ai", ["endpoint-openrouter-ai", "endpoint-openrouter-ai-2"]),
    ).toBe("endpoint-openrouter-ai-3");
  });

  it("falls back to a generic id for a URL with no usable host", () => {
    expect(apiEndpointId("not a url", [])).toBe("endpoint-custom");
  });

  it("never produces the built-in card's id", () => {
    expect(apiEndpointId("https://openai-api", [])).not.toBe(BUILTIN_API_ENDPOINT_ID);
  });
});

describe("buildApiEndpointBackend", () => {
  it("creates an enabled endpoint of the built-in card's kind", () => {
    const created = buildApiEndpointBackend({
      baseUrl: "example.com/v1",
      existingIds: [BUILTIN_API_ENDPOINT_ID],
    });
    expect(created).toMatchObject({
      id: "endpoint-example-com",
      kind: "openai_api",
      base_url: "https://example.com/v1",
      enabled: true,
      model_discovery: true,
      has_secret: false,
      // The built-in label asks the backend for the host-derived name.
      label: "OpenAI API",
    });
    expect(isAddedApiEndpoint(created)).toBe(true);
  });
});

describe("groupBackendCards", () => {
  const shape = (cards: AgentBackendConfig[]) =>
    groupBackendCards(cards).map((item) =>
      item.kind === "endpoints" ? item.endpoints.map((endpoint) => endpoint.id) : item.backend.id,
    );

  it("gathers every API endpoint into one card where the first one sits", () => {
    const cards = [
      backend({ id: "ollama", kind: "ollama" }),
      backend(),
      backend({ id: "codex", kind: "codex_native" }),
      backend({ id: "acp-goose", kind: "custom_acp" }),
      backend({ id: "endpoint-a" }),
      backend({ id: "endpoint-b" }),
    ];
    expect(shape(cards)).toEqual([
      "ollama",
      [BUILTIN_API_ENDPOINT_ID, "endpoint-a", "endpoint-b"],
      "codex",
      "acp-goose",
    ]);
  });

  it("is a one-tab card when nothing was added", () => {
    const cards = [backend({ id: "ollama", kind: "ollama" }), backend()];
    expect(shape(cards)).toEqual(["ollama", [BUILTIN_API_ENDPOINT_ID]]);
  });

  it("leads with the built-in endpoint whatever the stored order", () => {
    const cards = [backend({ id: "endpoint-a" }), backend({ id: "ollama", kind: "ollama" }), backend()];
    expect(shape(cards)).toEqual([[BUILTIN_API_ENDPOINT_ID, "endpoint-a"], "ollama"]);
  });

  it("draws no endpoints card when there is no API endpoint at all", () => {
    expect(shape([backend({ id: "ollama", kind: "ollama" })])).toEqual(["ollama"]);
  });
});
