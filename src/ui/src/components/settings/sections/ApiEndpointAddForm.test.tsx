// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentBackendConfig, BackendStatus } from "../../../services/tauri/agentBackends";

const api = vi.hoisted(() => ({
  saveAgentBackend: vi.fn(),
  saveAgentBackendSecret: vi.fn(),
  testAgentBackend: vi.fn(),
}));

vi.mock("../../../services/tauri/agentBackends", () => api);
vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: { error?: string }) =>
      options?.error ? `${key}: ${options.error}` : key,
  }),
}));

import { ApiEndpointAddForm } from "./ApiEndpointAddForm";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

const mounted: Array<{ root: Root; container: HTMLElement }> = [];

async function renderForm(existingIds: string[] = ["openai-api"]) {
  const onSaved = vi.fn();
  const onDone = vi.fn();
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mounted.push({ root, container });
  await act(async () => {
    root.render(
      <ApiEndpointAddForm
        heading={<div data-testid="heading">card heading</div>}
        existingIds={existingIds}
        onSaved={onSaved}
        onDone={onDone}
      />,
    );
  });
  return { container, onSaved, onDone };
}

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

async function fill(container: HTMLElement, url: string, key: string) {
  const [urlInput, keyInput] = Array.from(container.querySelectorAll("input"));
  await type(urlInput, url);
  if (key) await type(keyInput, key);
}

async function submit(container: HTMLElement) {
  await act(async () => {
    (container.querySelector("form") as HTMLFormElement).requestSubmit();
  });
  // Let the save → secret → test chain settle.
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 20));
  });
}

const stored = (backend: AgentBackendConfig): AgentBackendConfig[] => [
  { ...backend, label: "example.com" },
];

beforeEach(() => {
  api.saveAgentBackend.mockReset();
  api.saveAgentBackend.mockImplementation((backend: AgentBackendConfig) =>
    Promise.resolve(stored(backend)),
  );
  api.saveAgentBackendSecret.mockReset();
  api.saveAgentBackendSecret.mockResolvedValue(undefined);
  api.testAgentBackend.mockReset();
  api.testAgentBackend.mockImplementation(
    (backendId: string): Promise<BackendStatus> =>
      Promise.resolve({
        ok: true,
        message: "API key works. Found 3 model(s).",
        backends: [
          {
            ...(api.saveAgentBackend.mock.calls.at(-1)?.[0] as AgentBackendConfig),
            id: backendId,
            label: "example.com",
            detected_api_protocol: "anthropic_messages",
          },
        ],
      }),
  );
});

afterEach(async () => {
  for (const { root, container } of mounted.splice(0)) {
    await act(async () => {
      root.unmount();
    });
    container.remove();
  }
});

describe("ApiEndpointAddForm", () => {
  it("draws inside the card's own heading", async () => {
    const { container } = await renderForm();
    expect(container.querySelector('[data-testid="heading"]')).not.toBeNull();
    expect(container.querySelector("form")).not.toBeNull();
  });

  it("requires a Base URL", async () => {
    const { container, onDone } = await renderForm();
    await submit(container);
    expect(container.querySelector('[role="alert"]')?.textContent).toBe(
      "models_endpoint_add_required",
    );
    expect(api.saveAgentBackend).not.toHaveBeenCalled();
    expect(onDone).not.toHaveBeenCalled();
  });

  it("stores the endpoint and its key, tests it, and hands back its id", async () => {
    const { container, onSaved, onDone } = await renderForm();
    await fill(container, "example.com/v1", "sk-test");
    await submit(container);

    expect(api.saveAgentBackend).toHaveBeenCalledWith(
      expect.objectContaining({
        id: "endpoint-example-com",
        kind: "openai_api",
        base_url: "https://example.com/v1",
        enabled: true,
      }),
    );
    expect(api.saveAgentBackendSecret).toHaveBeenCalledWith({
      backend_id: "endpoint-example-com",
      value: "sk-test",
    });
    expect(api.testAgentBackend).toHaveBeenCalledWith("endpoint-example-com");
    // The tested endpoint (protocol detected, models listed) is what the page gets.
    expect(onSaved).toHaveBeenLastCalledWith([
      expect.objectContaining({
        id: "endpoint-example-com",
        detected_api_protocol: "anthropic_messages",
      }),
    ]);
    expect(onDone).toHaveBeenCalledWith("endpoint-example-com");
  });

  it("adds an endpoint without a key and leaves testing to its tab", async () => {
    const { container, onSaved, onDone } = await renderForm();
    await fill(container, "https://example.com/v1", "");
    await submit(container);

    expect(api.saveAgentBackend).toHaveBeenCalledTimes(1);
    expect(api.saveAgentBackendSecret).not.toHaveBeenCalled();
    expect(api.testAgentBackend).not.toHaveBeenCalled();
    expect(onSaved).toHaveBeenCalledTimes(1);
    expect(onDone).toHaveBeenCalledWith("endpoint-example-com");
  });

  it("stays open when the test fails, and a retry updates the same endpoint", async () => {
    api.testAgentBackend.mockResolvedValueOnce({
      ok: false,
      message: "example.com rejected the API key. Check the key and test again.",
    });
    const { container, onDone } = await renderForm();
    await fill(container, "https://example.com/v1", "wrong-key");
    await submit(container);

    expect(container.querySelector('[role="alert"]')?.textContent).toContain(
      "rejected the API key",
    );
    expect(onDone).not.toHaveBeenCalled();
    // The endpoint exists now, so the second button closes rather than cancels.
    expect(button(container, "models_endpoint_add_close")).toBeDefined();

    const keyInput = container.querySelectorAll("input")[1];
    await type(keyInput, "right-key");
    await submit(container);

    expect(api.saveAgentBackend).toHaveBeenCalledTimes(2);
    expect(
      api.saveAgentBackend.mock.calls.map((call) => (call[0] as AgentBackendConfig).id),
    ).toEqual(["endpoint-example-com", "endpoint-example-com"]);
    expect(api.saveAgentBackendSecret).toHaveBeenLastCalledWith({
      backend_id: "endpoint-example-com",
      value: "right-key",
    });
    expect(onDone).toHaveBeenCalledWith("endpoint-example-com");
  });

  it("closing after a failed test still hands back the endpoint that was stored", async () => {
    api.testAgentBackend.mockResolvedValueOnce({ ok: false, message: "unreachable" });
    const { container, onDone } = await renderForm();
    await fill(container, "https://example.com/v1", "sk-test");
    await submit(container);
    await click(button(container, "models_endpoint_add_close"));
    expect(onDone).toHaveBeenCalledWith("endpoint-example-com");
  });

  it("cancelling before anything is stored hands back nothing", async () => {
    const { container, onDone } = await renderForm();
    await click(button(container, "models_endpoint_add_cancel"));
    expect(onDone).toHaveBeenCalledWith(null);
    expect(api.saveAgentBackend).not.toHaveBeenCalled();
  });

  it("reports a failure to store the endpoint and adds nothing", async () => {
    api.saveAgentBackend.mockRejectedValueOnce("disk full");
    const { container, onSaved, onDone } = await renderForm();
    await fill(container, "https://example.com/v1", "sk-test");
    await submit(container);

    expect(container.querySelector('[role="alert"]')?.textContent).toBe("disk full");
    expect(onSaved).not.toHaveBeenCalled();
    expect(onDone).not.toHaveBeenCalled();
    expect(api.saveAgentBackendSecret).not.toHaveBeenCalled();
  });
});
