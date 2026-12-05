// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../stores/useAppStore";
import type { PinnedPrompt } from "../../services/tauri";
import { PinnedPromptsBar } from "./PinnedPromptsBar";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

function prompt(id: number): PinnedPrompt {
  return {
    id,
    repo_id: null,
    display_name: `Prompt ${id}`,
    prompt: `body ${id}`,
    auto_send: false,
    plan_mode: null,
    fast_mode: null,
    thinking_enabled: null,
    chrome_enabled: null,
    new_session: false,
    model: null,
    model_provider: null,
    sort_order: id,
    created_at: "2026-12-05T10:00:00Z",
  };
}

let root: Root | null = null;
let container: HTMLDivElement | null = null;

beforeEach(() => {
  useAppStore.setState({
    globalPinnedPrompts: [1, 2, 3, 4, 5, 6, 7].map(prompt),
    loadGlobalPinnedPrompts: () => Promise.resolve(),
  });
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root?.unmount());
  container?.remove();
  root = null;
  container = null;
});

describe("PinnedPromptsBar overflow", () => {
  it("uses a prompt picked from the +N menu and closes the menu", async () => {
    const onUse = vi.fn();
    await act(async () =>
      root!.render(<PinnedPromptsBar repoId={undefined} onUsePinnedPrompt={onUse} />),
    );
    const more = container!.querySelector<HTMLButtonElement>('button[aria-haspopup="menu"]')!;
    expect(more.textContent).toBe("+2");

    await act(async () => more.click());
    const menu = document.querySelector('[data-testid="pinned-prompts-overflow"]');
    expect(menu).not.toBeNull();
    const items = Array.from(menu!.querySelectorAll<HTMLElement>('[role="menuitem"]'));
    expect(items.map((el) => el.textContent?.trim())).toEqual(["Prompt 6", "Prompt 7"]);

    await act(async () => items[1].click());
    expect(onUse).toHaveBeenCalledTimes(1);
    expect(onUse).toHaveBeenCalledWith(expect.objectContaining({ id: 7 }));
    expect(document.querySelector('[data-testid="pinned-prompts-overflow"]')).toBeNull();
    expect(more.getAttribute("aria-expanded")).toBe("false");
  });
});
