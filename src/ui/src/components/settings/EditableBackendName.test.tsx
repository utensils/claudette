// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { EditableBackendName } from "./EditableBackendName";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

const mounted: Array<{ root: Root; container: HTMLElement }> = [];

async function renderName(label: string, onCommit = vi.fn()) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mounted.push({ root, container });
  await act(async () => {
    root.render(
      <EditableBackendName label={label} fallback="OpenAI API" onCommit={onCommit} />,
    );
  });
  return { container, onCommit };
}

async function startEditing(container: HTMLElement) {
  await act(async () => {
    (container.querySelector("button") as HTMLButtonElement).click();
  });
  return container.querySelector("input") as HTMLInputElement;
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

async function press(input: HTMLInputElement, key: string) {
  await act(async () => {
    input.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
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

describe("EditableBackendName", () => {
  it("reads as plain text until clicked", async () => {
    const { container } = await renderName("refracthub.com");
    expect(container.querySelector("input")).toBeNull();
    expect(container.querySelector("button")?.textContent).toBe("refracthub.com");
  });

  it("turns into an input holding the current name, and commits on Enter", async () => {
    const { container, onCommit } = await renderName("refracthub.com");
    const input = await startEditing(container);
    expect(input.value).toBe("refracthub.com");

    await type(input, "  Work gateway ");
    expect(onCommit).not.toHaveBeenCalled();
    await press(input, "Enter");
    expect(onCommit).toHaveBeenCalledWith("Work gateway");
    expect(container.querySelector("input")).toBeNull();
  });

  it("commits on blur", async () => {
    const { container, onCommit } = await renderName("refracthub.com");
    const input = await startEditing(container);
    await type(input, "Work gateway");
    await act(async () => {
      input.dispatchEvent(new FocusEvent("focusout", { bubbles: true }));
    });
    expect(onCommit).toHaveBeenCalledWith("Work gateway");
  });

  it("cancels on Escape without committing", async () => {
    const { container, onCommit } = await renderName("refracthub.com");
    const input = await startEditing(container);
    await type(input, "Half-typed");
    await press(input, "Escape");
    expect(onCommit).not.toHaveBeenCalled();
    expect(container.querySelector("button")?.textContent).toBe("refracthub.com");
  });

  it("commits the fallback when the name is cleared, asking for the automatic name", async () => {
    const { container, onCommit } = await renderName("Work gateway");
    const input = await startEditing(container);
    await type(input, "   ");
    await press(input, "Enter");
    expect(onCommit).toHaveBeenCalledWith("OpenAI API");
  });

  it("does not commit an unchanged name", async () => {
    const { container, onCommit } = await renderName("refracthub.com");
    const input = await startEditing(container);
    await press(input, "Enter");
    expect(onCommit).not.toHaveBeenCalled();
  });
});
