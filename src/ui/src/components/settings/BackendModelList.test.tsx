// @vitest-environment happy-dom

import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentBackendConfig, AgentBackendModel } from "../../services/tauri";
import { BackendModelList } from "./BackendModelList";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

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

const mounted: Array<{ root: Root; container: HTMLElement }> = [];

/** Mounts the list over real card-like state, so a click flows through
 *  `onChange` and back in as the next `backend`, as it does in the card. */
async function renderList(initial: AgentBackendConfig) {
  const latest = { current: initial };
  function Host() {
    const [config, setConfig] = useState(initial);
    latest.current = config;
    return (
      <BackendModelList
        backend={config}
        onChange={(patch) => setConfig((prev) => ({ ...prev, ...patch }))}
      />
    );
  }
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mounted.push({ root, container });
  await act(async () => {
    root.render(<Host />);
  });
  return { container, latest };
}

const boxes = (container: HTMLElement) =>
  Array.from(container.querySelectorAll<HTMLInputElement>('input[type="checkbox"]'));
const names = (container: HTMLElement) =>
  Array.from(container.querySelectorAll("li")).map(
    (item) => item.querySelector("label span:not([aria-hidden])")?.textContent,
  );
const button = (container: HTMLElement, text: string) =>
  Array.from(container.querySelectorAll("button")).find(
    (candidate) => candidate.textContent === text,
  ) as HTMLButtonElement;

async function click(element: HTMLElement) {
  await act(async () => {
    element.click();
  });
}

async function type(input: HTMLInputElement, value: string) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(
      input,
      value,
    );
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

afterEach(async () => {
  for (const { root, container } of mounted.splice(0)) {
    await act(async () => {
      root.unmount();
    });
    container.remove();
  }
});

describe("BackendModelList", () => {
  it("starts with every model checked, and unchecking one leaves the rest alone", async () => {
    const { container, latest } = await renderList(backend());
    expect(boxes(container).map((box) => box.checked)).toEqual([true, true, true]);

    await click(boxes(container)[0]);
    expect(boxes(container).map((box) => box.checked)).toEqual([false, true, true]);
    expect(latest.current.hidden_models).toEqual(["auto"]);

    await click(boxes(container)[0]);
    expect(boxes(container).map((box) => box.checked)).toEqual([true, true, true]);
    expect(latest.current.hidden_models).toEqual([]);
  });

  it("keeps rows in place when the selection changes", async () => {
    const { container } = await renderList(backend());
    const before = names(container);
    await click(boxes(container)[1]);
    expect(names(container)).toEqual(before);
  });

  it("locks the default model's box on", async () => {
    const { container } = await renderList(
      backend({ default_model: "grok-4.7", hidden_models: ["grok-4.7"] }),
    );
    const box = boxes(container)[2];
    expect(box.checked).toBe(true);
    expect(box.disabled).toBe(true);
    expect(container.textContent).toContain("models_backend_list_default_badge");
  });

  it("select none keeps only the default model; select all restores everything", async () => {
    const { container, latest } = await renderList(backend({ default_model: "claude-opus-5" }));
    await click(button(container, "models_backend_list_select_none"));
    expect(boxes(container).map((box) => box.checked)).toEqual([false, true, false]);
    expect(button(container, "models_backend_list_select_none").disabled).toBe(true);

    await click(button(container, "models_backend_list_select_all"));
    expect(latest.current.hidden_models).toEqual([]);
    expect(button(container, "models_backend_list_select_all").disabled).toBe(true);
  });

  it("applies the bulk actions to the filtered rows only", async () => {
    const { container, latest } = await renderList(backend());
    await type(container.querySelector('input[type="search"]') as HTMLInputElement, "claude");
    expect(names(container)).toEqual(["claude-opus-5"]);

    await click(button(container, "models_backend_list_select_none"));
    expect(latest.current.hidden_models).toEqual(["claude-opus-5"]);
  });

  it("can show just the checked rows", async () => {
    const { container } = await renderList(backend({ hidden_models: ["auto"] }));
    await click(button(container, "models_backend_list_selected_only"));
    expect(names(container)).toEqual(["claude-opus-5", "grok-4.7"]);
    expect(
      button(container, "models_backend_list_selected_only").getAttribute("aria-pressed"),
    ).toBe("true");
  });

  it("hides the custom-id input until asked, then adds ids on Enter and on comma", async () => {
    const { container, latest } = await renderList(backend());
    expect(container.querySelector("form")).toBeNull();

    await click(button(container, "models_backend_list_add"));
    const input = container.querySelector("form input") as HTMLInputElement;
    expect(input).not.toBeNull();

    // A comma commits what precedes it and keeps typing the rest.
    await type(input, "team-private, next");
    expect(latest.current.manual_models.map((entry) => entry.id)).toEqual(["team-private"]);
    expect(input.value).toBe("next");

    await act(async () => {
      (container.querySelector("form") as HTMLFormElement).requestSubmit();
    });
    expect(latest.current.manual_models.map((entry) => entry.id)).toEqual([
      "team-private",
      "next",
    ]);
    expect(input.value).toBe("");

    // Added models sit at the top of the same list, marked as custom.
    expect(names(container).slice(0, 2)).toEqual(["team-private", "next"]);
    const firstRow = container.querySelector("li") as HTMLElement;
    expect(firstRow.textContent).toContain("models_backend_list_custom_badge");
    expect(boxes(container)[0].checked).toBe(true);
  });

  it("removes a custom model from its row", async () => {
    const { container, latest } = await renderList(
      backend({ manual_models: [model("team-private", { discovered: false })] }),
    );
    const remove = container.querySelector(
      'button[aria-label="models_backend_list_remove"]',
    ) as HTMLButtonElement;
    expect(remove).not.toBeNull();
    await click(remove);
    expect(latest.current.manual_models).toEqual([]);
    expect(names(container)).toEqual(["auto", "claude-opus-5", "grok-4.7"]);
  });

  it("offers no remove button on models the endpoint reported", async () => {
    const { container } = await renderList(backend());
    expect(container.querySelector('button[aria-label="models_backend_list_remove"]')).toBeNull();
  });

  it("prompts for a refresh before anything is discovered, while still taking custom ids", async () => {
    const { container } = await renderList(backend({ discovered_models: [] }));
    expect(container.textContent).toContain("models_backend_list_empty");
    expect(container.querySelector('input[type="search"]')).toBeNull();
    expect(button(container, "models_backend_list_add")).toBeDefined();
  });
});
