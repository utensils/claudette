// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  handlers: new Map<string, (e: { payload: { factory_id: string } }) => void>(),
  unlisten: vi.fn(),
  listFactories: vi.fn(),
  getFactory: vi.fn(),
  listFactoryTasks: vi.fn(),
  listFactoryRuns: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (e: { payload: { factory_id: string } }) => void) => {
    mocks.handlers.set(name, handler);
    return mocks.unlisten;
  }),
}));
vi.mock("../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../services/tauri")>();
  return {
    ...actual,
    listFactories: mocks.listFactories,
    getFactory: mocks.getFactory,
    listFactoryTasks: mocks.listFactoryTasks,
    listFactoryRuns: mocks.listFactoryRuns,
  };
});

import { useAppStore } from "../stores/useAppStore";
import { makeFactory } from "../components/factory/testFixtures";
import { useFactorySync } from "./useFactorySync";

function Probe() {
  useFactorySync();
  return null;
}

let root: Root;

describe("useFactorySync", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    mocks.handlers.clear();
    mocks.unlisten.mockReset();
    mocks.getFactory.mockClear();
    mocks.listFactoryTasks.mockClear();
    mocks.listFactories.mockResolvedValue([makeFactory("f1"), makeFactory("f2")]);
    mocks.getFactory.mockImplementation(async (id: string) => makeFactory(id));
    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);
    useAppStore.setState({ factories: [], tasksByFactory: {}, runsByFactory: {}, factoryErrors: {} });
    root = createRoot(document.createElement("div"));
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("loads every factory with its tasks at start and refreshes one on a single debounced event", async () => {
    await act(async () => {
      root.render(<Probe />);
      await vi.advanceTimersByTimeAsync(0);
    });

    expect([...mocks.handlers.keys()]).toEqual(["factory-updated"]);
    expect(useAppStore.getState().factories.map((f) => f.id)).toEqual(["f1", "f2"]);
    expect(mocks.listFactoryTasks).toHaveBeenCalledTimes(2);

    mocks.getFactory.mockClear();
    const handler = mocks.handlers.get("factory-updated")!;
    await act(async () => {
      handler({ payload: { factory_id: "f1" } });
      handler({ payload: { factory_id: "f1" } });
      await vi.advanceTimersByTimeAsync(299);
    });
    expect(mocks.getFactory).not.toHaveBeenCalled();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(mocks.getFactory).toHaveBeenCalledTimes(1);
    expect(mocks.getFactory).toHaveBeenCalledWith("f1");
  });

  it("skips tasks and runs of archived factories at start", async () => {
    mocks.listFactories.mockResolvedValue([makeFactory("f1"), makeFactory("old", { status: "archived" })]);
    await act(async () => {
      root.render(<Probe />);
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(useAppStore.getState().factories.map((f) => f.id)).toEqual(["f1", "old"]);
    expect(mocks.getFactory.mock.calls.map((c) => c[0])).toEqual(["f1"]);
  });

  it("still loads when the listener cannot be registered, and unmounts without an unhandled rejection", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const { listen } = await import("@tauri-apps/api/event");
    vi.mocked(listen).mockRejectedValueOnce(new Error("no event bridge"));
    await act(async () => {
      root.render(<Probe />);
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(useAppStore.getState().factories.map((f) => f.id)).toEqual(["f1", "f2"]);
    expect(warn).toHaveBeenCalled();
    await act(async () => {
      root.unmount();
      await vi.advanceTimersByTimeAsync(0);
    });
    warn.mockRestore();
  });

  it("stops listening when unmounted", async () => {
    await act(async () => {
      root.render(<Probe />);
      await vi.advanceTimersByTimeAsync(0);
    });
    await act(async () => {
      root.unmount();
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(mocks.unlisten).toHaveBeenCalledTimes(1);
  });
});
