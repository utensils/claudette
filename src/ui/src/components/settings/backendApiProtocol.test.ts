import { describe, expect, it } from "vitest";
import type { AgentBackendConfig } from "../../services/tauri";
import {
  apiProtocolFromValue,
  apiProtocolValue,
  detectedApiProtocol,
  isOfficialOpenAiBase,
  protocolIsSelectable,
  showsApiProtocol,
} from "./backendApiProtocol";

function backend(overrides: Partial<AgentBackendConfig> = {}): AgentBackendConfig {
  return {
    id: "openai-api",
    label: "OpenAI API",
    kind: "openai_api",
    base_url: "https://example.com/v1",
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
    has_secret: true,
    ...overrides,
  };
}

describe("isOfficialOpenAiBase", () => {
  it("matches only api.openai.com, and an unset URL that defaults to it", () => {
    expect(isOfficialOpenAiBase(null)).toBe(true);
    expect(isOfficialOpenAiBase("")).toBe(true);
    expect(isOfficialOpenAiBase("https://api.openai.com")).toBe(true);
    expect(isOfficialOpenAiBase("https://API.OpenAI.com/v1/")).toBe(true);

    expect(isOfficialOpenAiBase("https://example.com/v1")).toBe(false);
    expect(isOfficialOpenAiBase("https://api.openai.com.example.com/v1")).toBe(false);
    expect(isOfficialOpenAiBase("http://localhost:4000")).toBe(false);
    expect(isOfficialOpenAiBase("example.com/v1")).toBe(false);
  });
});

describe("showsApiProtocol", () => {
  it("offers the choice only for the OpenAI API card on another endpoint", () => {
    expect(showsApiProtocol(backend())).toBe(true);
    expect(showsApiProtocol(backend({ base_url: "https://api.openai.com" }))).toBe(false);
    expect(showsApiProtocol(backend({ base_url: null }))).toBe(false);
    expect(showsApiProtocol(backend({ kind: "ollama" }))).toBe(false);
    expect(showsApiProtocol(backend({ kind: "custom_anthropic" }))).toBe(false);
  });
});

describe("protocolIsSelectable", () => {
  it("locks the field only for a Base URL that explicitly names OpenAI", () => {
    expect(protocolIsSelectable(backend({ base_url: "https://api.openai.com" }))).toBe(false);
    expect(protocolIsSelectable(backend({ base_url: "https://api.openai.com/v1" }))).toBe(false);

    expect(protocolIsSelectable(backend())).toBe(true);
    // A card still being set up: the protocol can be picked first.
    expect(protocolIsSelectable(backend({ base_url: null }))).toBe(true);
    expect(protocolIsSelectable(backend({ base_url: "   " }))).toBe(true);
    // Half-typed URLs must not flip the field off and on.
    expect(protocolIsSelectable(backend({ base_url: "https://" }))).toBe(true);
    expect(protocolIsSelectable(backend({ base_url: "https://api.open" }))).toBe(true);

    expect(protocolIsSelectable(backend({ kind: "ollama" }))).toBe(false);
  });
});

describe("protocol select value", () => {
  it("uses the empty value for auto-detect and round-trips a choice", () => {
    expect(apiProtocolValue(backend())).toBe("");
    expect(apiProtocolValue(backend({ api_protocol: null }))).toBe("");
    expect(apiProtocolValue(backend({ api_protocol: "anthropic_messages" }))).toBe(
      "anthropic_messages",
    );

    expect(apiProtocolFromValue("")).toBeNull();
    expect(apiProtocolFromValue("anthropic_messages")).toBe("anthropic_messages");
    expect(apiProtocolFromValue("openai_responses")).toBe("openai_responses");
    expect(apiProtocolFromValue("something-else")).toBeNull();
  });
});

describe("detectedApiProtocol", () => {
  it("reports what the backend found, or null before any probe", () => {
    expect(detectedApiProtocol(backend())).toBeNull();
    expect(
      detectedApiProtocol(backend({ detected_api_protocol: "anthropic_messages" })),
    ).toBe("anthropic_messages");
  });
});
