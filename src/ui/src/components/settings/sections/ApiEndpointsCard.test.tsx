// @vitest-environment happy-dom

import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentBackendConfig } from "../../../services/tauri/agentBackends";

const api = vi.hoisted(() => ({
  saveAgentBackend: vi.fn(),
  saveAgentBackendSecret: vi.fn(),
  testAgentBackend: vi.fn(),
}));

vi.mock("../../../services/tauri/agentBackends", () => api);
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

import { ApiEndpointsCard } from "./ApiEndpointsCard";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

function endpoint(overrides: Partial<AgentBackendConfig> = {}): AgentBackendConfig {
  return {
    id: "openai-api",
    label: "OpenAI API",
    kind: "openai_api",
    base_url: "https://api.openai.com",
    enabled: false,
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

const mounted: Array<{ root: Root; container: HTMLElement }> = [];

/** Hosts the card over real state, with a stand-in for the endpoint body. */
async function renderCard(initial: AgentBackendConfig[], canAdd = true) {
  const state = { set: (_: AgentBackendConfig[]) => {} };
  function Host() {
    const [endpoints, setEndpoints] = useState(initial);
    state.set = setEndpoints;
    return (
      <ApiEndpointsCard
        endpoints={endpoints}
        existingIds={endpoints.map((item) => item.id)}
        canAdd={canAdd}
        onSaved={setEndpoints}
        renderEndpoint={(selected, heading) => (
          <div>
            {heading({
              label: selected.label,
              onRename: (label) =>
                setEndpoints((current) =>
                  current.map((item) => (item.id === selected.id ? { ...item, label } : item)),
                ),
            })}
            <div data-testid="body">{selected.id}</div>
          </div>
        )}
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
  return { container, state };
}

const tabs = (container: HTMLElement) =>
  Array.from(container.querySelectorAll<HTMLElement>('[role="tab"]'));
const body = (container: HTMLElement) =>
  container.querySelector('[data-testid="body"]')?.textContent ?? null;
const addButton = (container: HTMLElement) =>
  container.querySelector<HTMLButtonElement>('button[aria-label="models_endpoint_add_button"]');

async function click(element: HTMLElement) {
  await act(async () => {
    element.click();
  });
}

beforeEach(() => {
  api.saveAgentBackend.mockReset();
  api.saveAgentBackendSecret.mockReset();
  api.testAgentBackend.mockReset();
});

afterEach(async () => {
  for (const { root, container } of mounted.splice(0)) {
    await act(async () => {
      root.unmount();
    });
    container.remove();
  }
});

describe("ApiEndpointsCard", () => {
  const builtin = endpoint();
  const refract = endpoint({
    id: "endpoint-refracthub-com",
    label: "refracthub.com",
    base_url: "https://refracthub.com/v1",
    enabled: true,
  });
  const router = endpoint({
    id: "endpoint-openrouter-ai",
    label: "openrouter.ai",
    base_url: "https://openrouter.ai/api/v1",
  });

  it("shows one tab per endpoint and a single body", async () => {
    const { container } = await renderCard([builtin, refract, router]);
    expect(tabs(container).map((tab) => tab.textContent)).toEqual([
      "OpenAI API",
      "refracthub.com",
      "openrouter.ai",
    ]);
    expect(container.querySelectorAll('[data-testid="body"]')).toHaveLength(1);
    expect(container.textContent).toContain("models_backend_api_endpoints");
  });

  it("opens on an endpoint that is switched on", async () => {
    const { container } = await renderCard([builtin, refract, router]);
    expect(body(container)).toBe("endpoint-refracthub-com");
    expect(tabs(container).map((tab) => tab.getAttribute("aria-selected"))).toEqual([
      "false",
      "true",
      "false",
    ]);
  });

  it("opens on the first endpoint when none is switched on", async () => {
    const { container } = await renderCard([builtin, router]);
    expect(body(container)).toBe("openai-api");
  });

  it("switches the body when a tab is clicked", async () => {
    const { container } = await renderCard([builtin, refract, router]);
    await click(tabs(container)[2]);
    expect(body(container)).toBe("endpoint-openrouter-ai");
    expect(tabs(container)[2].getAttribute("aria-selected")).toBe("true");
  });

  it("moves between tabs with the arrow keys", async () => {
    const { container } = await renderCard([builtin, refract, router]);
    const arrowRight = async (tab: HTMLElement) => {
      // The key lands on whatever in the tab holds focus.
      const target = tab.querySelector("button") ?? tab;
      await act(async () => {
        target.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
      });
    };
    await arrowRight(tabs(container)[1]);
    expect(body(container)).toBe("endpoint-openrouter-ai");
    await arrowRight(tabs(container)[2]);
    // Wraps round to the first tab.
    expect(body(container)).toBe("openai-api");
  });

  it("renames the selected endpoint from its own tab", async () => {
    const { container } = await renderCard([builtin, refract, router]);
    // Only the selected tab is a rename control; the others just select.
    const rename = container.querySelectorAll<HTMLButtonElement>(
      'button[title="models_backend_rename"]',
    );
    expect(rename).toHaveLength(1);
    expect(rename[0].closest('[role="tab"]')).toBe(tabs(container)[1]);

    await click(rename[0]);
    const input = container.querySelector(
      'input[aria-label="models_backend_rename"]',
    ) as HTMLInputElement;
    expect(input.value).toBe("refracthub.com");
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(
        input,
        "Work gateway",
      );
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(tabs(container).map((tab) => tab.textContent)).toEqual([
      "OpenAI API",
      "Work gateway",
      "openrouter.ai",
    ]);
    expect(body(container)).toBe("endpoint-refracthub-com");
  });

  it("numbers tabs that share a name, and edits the name without the number", async () => {
    const twin = endpoint({
      id: "endpoint-refracthub-com-2",
      label: "refracthub.com",
      base_url: "https://refracthub.com/v1",
      enabled: false,
    });
    const { container } = await renderCard([builtin, refract, twin]);
    expect(tabs(container).map((tab) => tab.textContent)).toEqual([
      "OpenAI API",
      "refracthub.com",
      "refracthub.com (2)",
    ]);
    await click(tabs(container)[2]);
    await click(
      container.querySelector('button[title="models_backend_rename"]') as HTMLButtonElement,
    );
    expect(
      (container.querySelector('input[aria-label="models_backend_rename"]') as HTMLInputElement)
        .value,
    ).toBe("refracthub.com");
  });

  it("marks which endpoints are switched on", async () => {
    const { container } = await renderCard([builtin, refract]);
    const dots = tabs(container).map((tab) => tab.querySelector("span[aria-hidden]")?.className);
    expect(dots[0]).not.toBe(dots[1]);
  });

  it("falls back when the selected endpoint is removed", async () => {
    const { container, state } = await renderCard([builtin, refract, router]);
    await click(tabs(container)[2]);
    await act(async () => {
      state.set([builtin, refract]);
    });
    expect(body(container)).toBe("endpoint-refracthub-com");
    expect(tabs(container)).toHaveLength(2);
  });

  it("turns into the new-endpoint form from the plus, and back on cancel", async () => {
    const { container } = await renderCard([builtin, refract]);
    await click(addButton(container) as HTMLButtonElement);

    expect(container.querySelector("form")).not.toBeNull();
    expect(body(container)).toBeNull();
    // The existing tabs stay; the new endpoint has a provisional one, and the
    // plus is gone while it is being entered.
    expect(tabs(container)).toHaveLength(2);
    expect(tabs(container).every((tab) => tab.getAttribute("aria-selected") === "false")).toBe(
      true,
    );
    expect(container.textContent).toContain("models_endpoint_new_tab");
    expect(addButton(container)).toBeNull();

    await click(
      Array.from(container.querySelectorAll("button")).find(
        (candidate) => candidate.textContent === "models_endpoint_add_cancel",
      ) as HTMLButtonElement,
    );
    expect(container.querySelector("form")).toBeNull();
    expect(body(container)).toBe("endpoint-refracthub-com");
  });

  it("leaves the form when an existing tab is clicked", async () => {
    const { container } = await renderCard([builtin, refract]);
    await click(addButton(container) as HTMLButtonElement);
    await click(tabs(container)[0]);
    expect(container.querySelector("form")).toBeNull();
    expect(body(container)).toBe("openai-api");
  });

  it("selects the endpoint it just added", async () => {
    const created = endpoint({
      id: "endpoint-example-com",
      label: "example.com",
      base_url: "https://example.com/v1",
      enabled: true,
    });
    api.saveAgentBackend.mockResolvedValue([builtin, refract, created]);
    const { container } = await renderCard([builtin, refract]);
    await click(addButton(container) as HTMLButtonElement);
    const url = container.querySelector("form input") as HTMLInputElement;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(
        url,
        "example.com/v1",
      );
      url.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      (container.querySelector("form") as HTMLFormElement).requestSubmit();
    });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20));
    });

    expect(tabs(container).map((tab) => tab.textContent)).toEqual([
      "OpenAI API",
      "refracthub.com",
      "example.com",
    ]);
    expect(body(container)).toBe("endpoint-example-com");
  });

  it("offers no plus when endpoints cannot be added", async () => {
    const { container } = await renderCard([builtin], false);
    expect(addButton(container)).toBeNull();
  });
});
