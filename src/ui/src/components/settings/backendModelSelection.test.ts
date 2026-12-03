import { describe, expect, it } from "vitest";
import type { AgentBackendConfig, AgentBackendModel } from "../../services/tauri";
import { pickerBackendModels } from "../chat/modelRegistry";
import {
  addCustomModels,
  backendModelRows,
  filterModelRows,
  formatContextWindow,
  parseModelIdList,
  removeCustomModel,
  setModelsSelected,
  supportsModelCuration,
} from "./backendModelSelection";

function model(id: string, overrides: Partial<AgentBackendModel> = {}): AgentBackendModel {
  return { id, label: id, context_window_tokens: 400_000, discovered: true, ...overrides };
}

function backend(overrides: Partial<AgentBackendConfig> = {}): AgentBackendConfig {
  return {
    id: "openai-api",
    label: "OpenAI API",
    kind: "openai_api",
    base_url: "https://example.com/v1",
    enabled: true,
    default_model: null,
    manual_models: [],
    discovered_models: [model("auto"), model("claude-opus-5"), model("grok-4.7")],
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

const selectedIds = (config: AgentBackendConfig) =>
  backendModelRows(config)
    .filter((row) => row.selected)
    .map((row) => row.id);

describe("supportsModelCuration", () => {
  it("is limited to the OpenAI API card", () => {
    expect(supportsModelCuration(backend())).toBe(true);
    expect(supportsModelCuration(backend({ kind: "ollama" }))).toBe(false);
    expect(supportsModelCuration(backend({ kind: "codex_native" }))).toBe(false);
    expect(supportsModelCuration(backend({ kind: "antigravity" }))).toBe(false);
  });
});

describe("backendModelRows", () => {
  it("starts with every model checked", () => {
    expect(selectedIds(backend())).toEqual(["auto", "claude-opus-5", "grok-4.7"]);
  });

  it("unchecks only the hidden models", () => {
    expect(selectedIds(backend({ hidden_models: ["auto"] }))).toEqual([
      "claude-opus-5",
      "grok-4.7",
    ]);
  });

  it("keeps the default model checked and flags it", () => {
    const rows = backendModelRows(
      backend({ hidden_models: ["auto", "grok-4.7"], default_model: "grok-4.7" }),
    );
    expect(rows.find((row) => row.id === "grok-4.7")).toMatchObject({
      isDefault: true,
      selected: true,
    });
  });

  it("puts custom ids first and marks them", () => {
    const rows = backendModelRows(
      backend({ manual_models: [model("team-private", { discovered: false })] }),
    );
    expect(rows.map((row) => [row.id, row.custom])).toEqual([
      ["team-private", true],
      ["auto", false],
      ["claude-opus-5", false],
      ["grok-4.7", false],
    ]);
  });

  it("shows a custom id the endpoint now reports as a discovered model, once", () => {
    const rows = backendModelRows(
      backend({ manual_models: [model("grok-4.7", { discovered: false })] }),
    );
    expect(rows.filter((row) => row.id === "grok-4.7")).toEqual([
      expect.objectContaining({ custom: false }),
    ]);
  });

  it("reports a context window only when the endpoint gave a distinct one", () => {
    const rows = backendModelRows(
      backend({
        discovered_models: [model("plain"), model("big", { context_window_tokens: 1_048_576 })],
      }),
    );
    expect(rows.map((row) => row.contextWindowTokens)).toEqual([null, 1_048_576]);
  });

  it("agrees with the chat model picker about what is listed", () => {
    const config = backend({
      hidden_models: ["auto", "team-private"],
      default_model: "auto",
      manual_models: [
        model("team-private", { discovered: false }),
        model("other-private", { discovered: false }),
      ],
    });
    expect(selectedIds(config).sort()).toEqual(
      pickerBackendModels(config)
        .map((entry) => entry.id)
        .sort(),
    );
  });
});

describe("filterModelRows", () => {
  const rows = backendModelRows(backend({ hidden_models: ["auto"] }));

  it("matches case-insensitively on id", () => {
    expect(filterModelRows(rows, " GROK ", false).map((row) => row.id)).toEqual(["grok-4.7"]);
    expect(filterModelRows(rows, "no-such-model", false)).toEqual([]);
  });

  it("narrows to checked rows on request", () => {
    expect(filterModelRows(rows, "", true).map((row) => row.id)).toEqual([
      "claude-opus-5",
      "grok-4.7",
    ]);
    expect(filterModelRows(rows, "", false)).toHaveLength(3);
  });
});

describe("setModelsSelected", () => {
  it("unchecking one model hides that model and nothing else", () => {
    // The reported bug: with everything listed, clicking one model to
    // deselect it instead selected it alone and dropped all the others.
    const hidden = setModelsSelected(backend(), ["auto"], false);
    expect(hidden).toEqual(["auto"]);
    expect(selectedIds(backend({ hidden_models: hidden }))).toEqual([
      "claude-opus-5",
      "grok-4.7",
    ]);
  });

  it("checking a model again unhides only that model", () => {
    const config = backend({ hidden_models: ["auto", "grok-4.7"] });
    expect(setModelsSelected(config, ["auto"], true)).toEqual(["grok-4.7"]);
  });

  it("select none keeps the default model, select all clears everything", () => {
    const config = backend({ default_model: "claude-opus-5" });
    const all = config.discovered_models.map((entry) => entry.id);
    const hidden = setModelsSelected(config, all, false);
    expect(hidden).toEqual(["auto", "grok-4.7"]);
    expect(setModelsSelected({ ...config, hidden_models: hidden }, all, true)).toEqual([]);
  });

  it("does not record a model twice", () => {
    const config = backend({ hidden_models: ["auto"] });
    expect(setModelsSelected(config, ["auto", "grok-4.7"], false)).toEqual(["auto", "grok-4.7"]);
  });
});

describe("parseModelIdList", () => {
  it("splits on commas and newlines, trimming and dropping blanks and repeats", () => {
    expect(parseModelIdList(" a , b,,\nc , a ")).toEqual(["a", "b", "c"]);
    expect(parseModelIdList("")).toEqual([]);
  });

  it("keeps ids that contain slashes and colons intact", () => {
    expect(parseModelIdList("anthropic/claude-sonnet-4.5, qwen3:32b")).toEqual([
      "anthropic/claude-sonnet-4.5",
      "qwen3:32b",
    ]);
  });
});

describe("addCustomModels", () => {
  it("adds new ids as custom models at the card's default context window", () => {
    const patch = addCustomModels(backend(), "team-private, other-private");
    expect(patch.manual_models).toEqual([
      { id: "team-private", label: "team-private", context_window_tokens: 400_000, discovered: false },
      { id: "other-private", label: "other-private", context_window_tokens: 400_000, discovered: false },
    ]);
  });

  it("does not duplicate a known id, but checks it", () => {
    const config = backend({
      hidden_models: ["grok-4.7", "auto"],
      manual_models: [model("team-private", { discovered: false })],
    });
    const patch = addCustomModels(config, "grok-4.7, team-private");
    expect(patch.manual_models).toHaveLength(1);
    expect(patch.hidden_models).toEqual(["auto"]);
  });
});

describe("removeCustomModel", () => {
  it("drops the model and its hidden entry", () => {
    const config = backend({
      hidden_models: ["team-private", "auto"],
      manual_models: [model("team-private", { discovered: false })],
    });
    expect(removeCustomModel(config, "team-private")).toEqual({
      manual_models: [],
      hidden_models: ["auto"],
      default_model: null,
    });
  });

  it("clears the default model when that is the one removed", () => {
    const config = backend({
      default_model: "team-private",
      manual_models: [model("team-private", { discovered: false })],
    });
    expect(removeCustomModel(config, "team-private").default_model).toBeNull();
    expect(removeCustomModel(config, "something-else").default_model).toBe("team-private");
  });
});

describe("formatContextWindow", () => {
  it("renders compact K and M labels", () => {
    expect(formatContextWindow(128_000)).toBe("128K");
    expect(formatContextWindow(262_144)).toBe("262K");
    expect(formatContextWindow(1_000_000)).toBe("1M");
    expect(formatContextWindow(1_048_576)).toBe("1.05M");
  });
});
