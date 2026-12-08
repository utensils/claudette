// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ getFactoryOverview: vi.fn() }));
vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});

import "../../../i18n";
import { useAppStore } from "../../../stores/useAppStore";
import { makeSnapshot } from "../testFixtures";
import { makeNeed, makeOverview } from "./overviewFixtures";
import { NeedsYouLink } from "./NeedsYouLink";
import { resetOverviewCache } from "./useFactoryOverview";

let root: Root;
let container: HTMLElement;

describe("NeedsYouLink", () => {
  beforeEach(() => {
    resetOverviewCache();
    mocks.getFactoryOverview.mockReset();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });
  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  async function render(over: Parameters<typeof makeSnapshot>[1], needs = [makeNeed()]) {
    mocks.getFactoryOverview.mockResolvedValue(makeOverview({ needs_you: needs }));
    useAppStore.setState({ statusByFactory: { f1: makeSnapshot({}, over) } });
    await act(async () => {
      root.render(<NeedsYouLink factoryId="f1" />);
    });
    for (let i = 0; i < 4; i++) await act(async () => Promise.resolve());
  }

  it("counts what the Needs-you panel counts: the budget action is not one", async () => {
    await render(
      { open_owner_actions_total: 2 },
      [makeNeed({ event_id: 1 }), makeNeed({ event_id: 2, budget_reached: true })],
    );
    const link = container.querySelector("[data-testid=needs-you-link]")!;
    expect(link.getAttribute("data-count")).toBe("1");
    expect(link.textContent).toBe("1 thing needs you. See it in Overview");
  });

  it("shows nothing when only the budget action is open", async () => {
    await render({ open_owner_actions_total: 1 }, [makeNeed({ budget_reached: true })]);
    expect(container.querySelector("[data-testid=needs-you-link]")).toBeNull();
  });
});
