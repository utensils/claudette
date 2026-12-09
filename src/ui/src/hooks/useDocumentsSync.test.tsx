// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanupUi, renderUi } from "../components/ui/test-render";

const mocks = vi.hoisted(() => ({
  handlers: [] as Array<(event: { payload: unknown }) => void>,
  unlisten: vi.fn(),
  listen: vi.fn(),
  searchDocuments: vi.fn(),
  countDocuments: vi.fn(),
  getDocumentsAvailability: vi.fn(),
  getDocumentFacets: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));
vi.mock("../services/tauri/documents", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../services/tauri/documents")>()),
  searchDocuments: mocks.searchDocuments,
  countDocuments: mocks.countDocuments,
  getDocumentsAvailability: mocks.getDocumentsAvailability,
  getDocumentFacets: mocks.getDocumentFacets,
}));

import { DOCUMENTS_REFRESH_DELAY_MS } from "../stores/slices/documentsSlice";
import { useAppStore } from "../stores/useAppStore";
import { useDocumentsSync } from "./useDocumentsSync";

function Probe() {
  useDocumentsSync();
  return null;
}

const changed = {
  payload: {
    document_id: "d1",
    version: 2,
    kind: "edited",
    chat_session_id: "s1",
    workspace_id: "w1",
  },
};

describe("useDocumentsSync", () => {
  beforeEach(() => {
    mocks.handlers.length = 0;
    mocks.unlisten.mockReset();
    mocks.listen.mockReset().mockImplementation(async (name: string, handler) => {
      if (name === "document-changed") mocks.handlers.push(handler);
      return mocks.unlisten;
    });
    mocks.searchDocuments.mockReset().mockResolvedValue([]);
    mocks.countDocuments.mockReset().mockResolvedValue(0);
    mocks.getDocumentFacets.mockReset().mockResolvedValue({
      repositories: [],
      workspaces: [],
      harnesses: [],
      tags: [],
      pinned_count: 0,
    });
    mocks.getDocumentsAvailability.mockReset().mockResolvedValue({ available: true, reason: null });
    useAppStore.setState({ documentsAvailability: null });
  });

  afterEach(async () => {
    await cleanupUi();
    vi.useRealTimers();
  });

  it("tolerates a null availability reply and a rejecting listen, with no unhandled rejection", async () => {
    const unhandled = vi.fn();
    process.on("unhandledRejection", unhandled);
    mocks.getDocumentsAvailability.mockResolvedValue(null);
    mocks.listen.mockReset().mockRejectedValue(new Error("no bridge"));
    const view = await renderUi(<Probe />);
    await vi.waitFor(() =>
      expect(useAppStore.getState().documentsAvailability?.available).toBe(false),
    );
    await cleanupUi();
    void view;
    await new Promise((r) => setTimeout(r, 20));
    process.off("unhandledRejection", unhandled);
    expect(unhandled).not.toHaveBeenCalled();
    expect(mocks.searchDocuments).not.toHaveBeenCalled();
  });

  it("subscribes once, refreshes the list on a burst of events once, and unsubscribes", async () => {
    await renderUi(<Probe />);
    await vi.waitFor(() => expect(mocks.handlers).toHaveLength(1));
    // The availability read loads the list once.
    await vi.waitFor(() => expect(mocks.searchDocuments).toHaveBeenCalledTimes(1));

    vi.useFakeTimers();
    mocks.handlers[0](changed);
    mocks.handlers[0](changed);
    mocks.handlers[0](changed);
    await vi.advanceTimersByTimeAsync(DOCUMENTS_REFRESH_DELAY_MS);
    expect(mocks.searchDocuments).toHaveBeenCalledTimes(2);
    expect(mocks.countDocuments).toHaveBeenCalledTimes(4);
    // Each event reloads the filter choices (and the pinned count).
    expect(mocks.getDocumentFacets).toHaveBeenCalledTimes(4);
    vi.useRealTimers();

    await cleanupUi();
    await vi.waitFor(() => expect(mocks.unlisten).toHaveBeenCalledTimes(1));
    expect(mocks.listen).toHaveBeenCalledTimes(1);
  });
});
