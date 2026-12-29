// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    startDragging: vi.fn().mockResolvedValue(undefined),
  }),
}));

const roots: Root[] = [];

async function render(node: React.ReactNode): Promise<HTMLElement> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  roots.push(root);
  await act(async () => {
    root.render(node);
  });
  return container;
}

describe("left sidebar toggle placement on macOS", () => {
  afterEach(async () => {
    for (const root of roots.splice(0)) {
      await act(async () => root.unmount());
    }
    document.body.innerHTML = "";
    vi.unstubAllGlobals();
    vi.resetModules();
  });

  it("pins the toggle beside the traffic lights and keeps it out of the panel header", async () => {
    vi.stubGlobal("navigator", { ...navigator, platform: "MacIntel" });
    vi.resetModules();
    const toggles = await import("./PanelToggles");
    const { PanelHeader } = await import("./PanelHeader");
    const headerStyles = (await import("./PanelHeader.module.css")).default;
    const toggleStyles = (await import("./PanelToggles.module.css")).default;

    expect(toggles.SIDEBAR_TOGGLE_IN_TITLE_BAR).toBe(true);

    const header = await render(<PanelHeader left={<span>Title</span>} />);
    expect(header.querySelector(`.${headerStyles.header} button`)).toBeNull();

    const titleBar = await render(<toggles.TitleBarSidebarToggle />);
    const button = titleBar.querySelector("button");
    expect(button?.classList.contains(toggleStyles.titleBar)).toBe(true);
  });

  it("suppresses WorkspacePanelHeader's right sidebar toggle only when an outer host owns it", async () => {
    const { RightSidebarToggleHost } = await import("./PanelToggles");
    const { WorkspacePanelHeader } = await import("./WorkspacePanelHeader");

    const unowned = await render(
      <RightSidebarToggleHost owned={false}>
        <WorkspacePanelHeader />
      </RightSidebarToggleHost>,
    );
    expect(unowned.querySelector('button[aria-label="panel_toggle_changes"]')).not.toBeNull();

    const owned = await render(
      <RightSidebarToggleHost owned={true}>
        <WorkspacePanelHeader />
      </RightSidebarToggleHost>,
    );
    expect(owned.querySelector('button[aria-label="panel_toggle_changes"]')).toBeNull();
  });
});
