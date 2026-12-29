// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const tauri = vi.hoisted(() => ({
  listRepoOpenPullRequests: vi.fn(),
  refreshRepoScmLists: vi.fn(),
}));
vi.mock("../services/tauri", () => tauri);

import { useAppStore } from "../stores/useAppStore";
import { actUi, cleanupUi, renderUi } from "../components/ui/test-render";
import { useRepoOpenPullRequests } from "./useRepoOpenPullRequests";

function Probe() {
  useRepoOpenPullRequests("r1", "open");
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
const calls = () => tauri.listRepoOpenPullRequests.mock.calls.length;

beforeEach(() => {
  vi.useFakeTimers();
  visibility = "visible";
  vi.spyOn(document, "visibilityState", "get").mockImplementation(() => visibility);
  tauri.listRepoOpenPullRequests.mockReset().mockResolvedValue({
    pull_requests: [],
    scope: "open",
    fetched_at: "2026-01-01T00:00:00Z",
    error: null,
    unsupported: false,
    provider: "github",
  });
  useAppStore.setState({
    projectViewIssuesPrsEnabled: false,
    repoPullRequestsByRepoId: {},
    settingsOpen: false,
  });
});

afterEach(async () => {
  await cleanupUi();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("useRepoOpenPullRequests polling", () => {
  it("fetches and polls with the issues setting off", async () => {
    await renderUi(<Probe />);
    expect(calls()).toBe(1);
    await advance(60_000);
    expect(calls()).toBe(2);
  });

  it("stops while the window is hidden and resumes when shown", async () => {
    await renderUi(<Probe />);
    await setVisibility("hidden");
    await advance(300_000);
    expect(calls()).toBe(1);
    await setVisibility("visible");
    expect(calls()).toBe(2);
    await advance(60_000);
    expect(calls()).toBe(3);
  });

  it("stops once the list unmounts (another view or tab)", async () => {
    await renderUi(<Probe />);
    await cleanupUi();
    await advance(300_000);
    expect(calls()).toBe(1);
  });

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
    const slow = await tauri.listRepoOpenPullRequests.mock.results[0].value;
    tauri.listRepoOpenPullRequests.mockImplementationOnce(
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

describe("overlapping fetches", () => {
  it("never lets an older response replace a newer one", async () => {
    const pending: ((fetchedAt: string) => void)[] = [];
    tauri.listRepoOpenPullRequests.mockImplementation(
      () =>
        new Promise((resolve) =>
          pending.push((fetched_at) => resolve({ scope: "open", fetched_at })),
        ),
    );
    const stored = () => useAppStore.getState().repoPullRequestsByRepoId.r1?.open?.fetched_at;
    await renderUi(<Probe />);
    await setVisibility("visible");
    expect(pending).toHaveLength(2);

    await actUi(() => pending[1]("newer"));
    await actUi(() => pending[0]("older"));
    expect(stored()).toBe("newer");
  });

  it("still applies responses that arrive in order", async () => {
    const pending: ((fetchedAt: string) => void)[] = [];
    tauri.listRepoOpenPullRequests.mockImplementation(
      () =>
        new Promise((resolve) =>
          pending.push((fetched_at) => resolve({ scope: "open", fetched_at })),
        ),
    );
    const stored = () => useAppStore.getState().repoPullRequestsByRepoId.r1?.open?.fetched_at;
    await renderUi(<Probe />);
    await setVisibility("visible");
    await actUi(() => pending[0]("first"));
    expect(stored()).toBe("first");
    await actUi(() => pending[1]("second"));
    expect(stored()).toBe("second");
  });
});
