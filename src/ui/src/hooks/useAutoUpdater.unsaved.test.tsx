// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { UpdateBanner } from "../components/layout/UpdateBanner";
import { useAppStore } from "../stores/useAppStore";
import type { Workspace } from "../types";
import { installWhenIdle, useAutoUpdater } from "./useAutoUpdater";

const mocks = vi.hoisted(() => ({
  installPendingUpdate: vi.fn(),
  syncWindowWork: vi.fn(),
  calls: [] as string[],
}));
vi.mock("../services/tauri", () => ({
  installPendingUpdate: mocks.installPendingUpdate,
  checkForUpdatesWithChannel: vi.fn(),
  getAppSetting: vi.fn().mockResolvedValue(null),
  setAppSetting: vi.fn(),
  openUrl: vi.fn(),
}));
vi.mock("./useWindowWork", () => ({ syncWindowWork: mocks.syncWindowWork }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn().mockResolvedValue(() => {}) }));

const initial = useAppStore.getState();
let root: Root;
let host: HTMLElement;

function App() {
  useAutoUpdater();
  return <UpdateBanner />;
}

const change = (fn: () => void) => act(async () => fn());
const unsaved = (is: boolean) => change(() => useAppStore.getState().setEditorUnsaved("e", is));
const agents = (status: string) =>
  change(() =>
    useAppStore.setState({
      workspaces: [{ id: "w", status: "Active", agent_status: status } as Workspace],
    }),
  );
const button = (label: string) =>
  [...host.querySelectorAll("button")].find((b) => b.textContent === label)!;

beforeEach(async () => {
  vi.useFakeTimers();
  mocks.calls.length = 0;
  mocks.syncWindowWork.mockReset().mockImplementation(async () => {
    mocks.calls.push("report");
  });
  // The app restarts: the call never comes back.
  mocks.installPendingUpdate.mockReset().mockImplementation((automatic: boolean) => {
    mocks.calls.push(automatic ? "install by itself" : "install");
    return new Promise(() => {});
  });
  useAppStore.setState(initial, true);
  useAppStore.setState({ updateAvailable: true, updateVersion: "2.0.0" });
  host = document.createElement("div");
  root = createRoot(host);
  await act(async () => root.render(<App />));
});

afterEach(async () => {
  await act(async () => root.unmount());
  vi.useRealTimers();
});

describe("an update with unsaved changes", () => {
  it("does not install by itself until they are saved, and says so", async () => {
    await unsaved(true);
    await agents("Running");
    await change(() => installWhenIdle());
    // As before, the banner goes away while agents run.
    expect(host.textContent).toBe("");
    await agents("Idle");
    expect(mocks.calls).toEqual([]);
    expect(host.textContent).toContain("Will install when your changes are saved or discarded");
    await unsaved(false);
    expect(mocks.calls).toEqual(["report", "install by itself"]);
  });

  it("waits when 'When Idle' is chosen with no agent running", async () => {
    await unsaved(true);
    await change(() => button("When Idle").click());
    expect(mocks.calls).toEqual([]);
    expect(host.textContent).toContain("Will install when your changes are saved or discarded");
  });

  it("leaves the question to the app when it is installed by hand", async () => {
    await unsaved(true);
    mocks.installPendingUpdate.mockResolvedValue("held");
    await change(() => button("Install Now").click());
    expect(mocks.installPendingUpdate).toHaveBeenCalledExactlyOnceWith(false);
    // They said no: nothing failed, and nothing goes on by itself.
    const state = useAppStore.getState();
    expect([state.updateDownloading, state.updateError, state.updateInstallWhenIdle]).toEqual([
      false,
      null,
      false,
    ]);
    await act(async () => vi.advanceTimersByTimeAsync(60_000));
    expect(mocks.installPendingUpdate).toHaveBeenCalledOnce();
    expect(button("Install Now")).toBeTruthy();
  });

  it("goes on after it was held for changes made during the download", async () => {
    let answer: (held: "held") => void = () => {};
    mocks.installPendingUpdate.mockImplementationOnce(() => new Promise((r) => (answer = r)));
    await change(() => installWhenIdle());
    await unsaved(true);
    await change(() => answer("held"));
    expect(useAppStore.getState().updateError).toBeNull();
    expect(host.textContent).toContain("Will install when your changes are saved or discarded");
    await act(async () => vi.advanceTimersByTimeAsync(60_000));
    expect(mocks.installPendingUpdate).toHaveBeenCalledOnce();
    await unsaved(false);
    expect(mocks.installPendingUpdate).toHaveBeenCalledTimes(2);
  });

  it("looks again when the changes were gone before it was held", async () => {
    await agents("Running");
    await change(() => installWhenIdle());
    mocks.installPendingUpdate.mockResolvedValueOnce("held");
    await agents("Idle");
    expect(mocks.installPendingUpdate).toHaveBeenCalledOnce();
    await act(async () => vi.advanceTimersByTimeAsync(5_000));
    expect(mocks.installPendingUpdate).toHaveBeenCalledTimes(2);
  });
});
