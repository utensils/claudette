// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const tauri = vi.hoisted(() => ({
  listRepoOpenIssues: vi.fn(),
  refreshRepoScmLists: vi.fn(),
}));
vi.mock("../services/tauri", () => tauri);

import { useAppStore } from "../stores/useAppStore";
import { actUi, cleanupUi, renderUi } from "../components/ui/test-render";
import { useRepoOpenIssues } from "./useRepoOpenIssues";

function Probe() {
  useRepoOpenIssues("r1", "open");
  return null;
}

let visibility: DocumentVisibilityState = "visible";
const setVisibility = (next: DocumentVisibilityState) => {
  visibility = next;
  return actUi(() => {
    document.dispatchEvent(new Event("visibilitychange"));
  });
};
const advance = (ms: number) => vi.advanceTimersByTimeAsync(ms);
const calls = () => tauri.listRepoOpenIssues.mock.calls.length;

beforeEach(() => {
  vi.useFakeTimers();
  visibility = "visible";
  vi.spyOn(document, "visibilityState", "get").mockImplementation(() => visibility);
  tauri.listRepoOpenIssues.mockReset().mockResolvedValue({
    issues: [],
    scope: "open",
    fetched_at: "2026-01-01T00:00:00Z",
    error: null,
    unsupported: false,
    provider: "github",
  });
  useAppStore.setState({
    projectViewIssuesPrsEnabled: true,
    repoIssuesByRepoId: {},
    settingsOpen: false,
  });
});

afterEach(async () => {
  await cleanupUi();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("useRepoOpenIssues polling", () => {
  it("stops while Settings covers the page and refetches on return", async () => {
    await renderUi(<Probe />);
    await actUi(() => useAppStore.setState({ settingsOpen: true }));
    await advance(300_000);
    expect(calls()).toBe(1);
    await actUi(() => useAppStore.setState({ settingsOpen: false }));
    expect(calls()).toBe(2);
  });

  it("keeps a single polling chain across a hide and show during a poll", async () => {
    await renderUi(<Probe />);
    let finish: () => void = () => {};
    const slow = await tauri.listRepoOpenIssues.mock.results[0].value;
    tauri.listRepoOpenIssues.mockImplementationOnce(
      () => new Promise((resolve) => (finish = () => resolve(slow))),
    );
    await advance(60_000);
    await setVisibility("hidden");
    await setVisibility("visible");
    await actUi(finish);
    const before = calls();
    await advance(60_000);
    expect(calls()).toBe(before + 1);
  });
});
