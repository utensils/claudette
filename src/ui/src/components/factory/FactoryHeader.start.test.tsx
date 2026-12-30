// @vitest-environment happy-dom
// "Start" in the header: only for a paused draft that was never started.

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  pauseFactory: vi.fn(),
  resumeFactory: vi.fn(),
  getFactory: vi.fn(),
  listFactoryTasks: vi.fn(),
  listFactoryRuns: vi.fn(),
  getFactoryStatus: vi.fn(),
  getFactoryUsage: vi.fn(),
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string) => key,
    i18n: { language: "en" },
  }),
}));
vi.mock("../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../services/tauri")>();
  return { ...actual, ...mocks };
});

import { useAppStore } from "../../stores/useAppStore";
import type { FactoryStatus } from "../../types/factory";
import { FactoryHeader } from "./FactoryHeader";
import { makeFactory, makeSnapshot } from "./testFixtures";

let root: Root;
let container: HTMLElement;

async function render(status: FactoryStatus, neverStarted: boolean | undefined) {
  useAppStore.setState({
    statusByFactory: { f1: makeSnapshot({}, { status, never_started: neverStarted }) },
  });
  await act(async () => {
    root.render(<FactoryHeader factory={makeFactory("f1", { status })} tab="overview" onTab={vi.fn()} />);
  });
}

const actions = () =>
  [...container.querySelectorAll<HTMLButtonElement>("button")]
    .map((b) => b.textContent)
    .filter((t) => t?.startsWith("header."));

describe("FactoryHeader start for a draft", () => {
  beforeEach(() => {
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.resumeFactory.mockResolvedValue(makeFactory("f1"));
    mocks.getFactory.mockResolvedValue(makeFactory("f1"));
    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);
    useAppStore.setState({ factories: [makeFactory("f1")], factoryErrors: {}, statusErrors: {} });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("offers Start, and resumes, for a paused factory that never started", async () => {
    await render("paused", true);
    expect(actions()).toEqual(["header.start", "header.complete", "header.export"]);
    await act(async () => {
      container.querySelector<HTMLButtonElement>("button")!.click();
    });
    expect(mocks.resumeFactory).toHaveBeenCalledWith("f1");
  });

  it("offers Resume, not Start, for a paused factory that has run", async () => {
    await render("paused", false);
    expect(actions()).toEqual(["header.resume", "header.complete", "header.export"]);
    await render("paused", undefined);
    expect(actions()).toEqual(["header.resume", "header.complete", "header.export"]);
  });

  it("never offers Start for an archived or completed factory, even with the flag set", async () => {
    for (const status of ["archived", "completed"] as const) {
      await render(status, true);
      expect(actions(), status).toEqual(["header.export"]);
    }
  });

  it("offers Pause, not Start, for an active factory", async () => {
    await render("active", true);
    expect(actions()).toEqual(["header.pause", "header.complete", "header.export"]);
  });

  it("a double click on Start resumes exactly once", async () => {
    let finish: (v: unknown) => void = () => {};
    mocks.resumeFactory.mockReturnValue(new Promise((resolve) => (finish = resolve)));
    await render("paused", true);
    const start = container.querySelector<HTMLButtonElement>("button")!;
    await act(async () => {
      start.click();
      start.click();
    });
    await act(async () => {
      start.click();
    });
    expect(mocks.resumeFactory).toHaveBeenCalledTimes(1);
    await act(async () => {
      finish(makeFactory("f1"));
    });
  });
});
