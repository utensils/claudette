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
  relayListReceivedDocs: vi.fn(),
  receivedHandlers: [] as Array<(event: { payload: unknown }) => void>,
}));

vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));
vi.mock("../services/tauri/documents", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../services/tauri/documents")>()),
  searchDocuments: mocks.searchDocuments,
  countDocuments: mocks.countDocuments,
  getDocumentsAvailability: mocks.getDocumentsAvailability,
  getDocumentFacets: mocks.getDocumentFacets,
}));

vi.mock("../services/tauri/relayDocuments", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../services/tauri/relayDocuments")>()),
  relayListReceivedDocs: mocks.relayListReceivedDocs,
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
    mocks.receivedHandlers.length = 0;
    mocks.relayListReceivedDocs.mockReset().mockResolvedValue([]);
    mocks.unlisten.mockReset();
    mocks.listen.mockReset().mockImplementation(async (name: string, handler) => {
      if (name === "document-changed") mocks.handlers.push(handler);
      if (name === "document-received") mocks.receivedHandlers.push(handler);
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

  it("refreshes \"Shared with me\" on document-received, apart from the library", async () => {
    await renderUi(<Probe />);
    await vi.waitFor(() => expect(mocks.receivedHandlers).toHaveLength(1));
    await vi.waitFor(() => expect(mocks.relayListReceivedDocs).toHaveBeenCalledTimes(1));
    const searches = mocks.searchDocuments.mock.calls.length;
    mocks.relayListReceivedDocs.mockResolvedValue([{ id: "r1" }]);
    mocks.receivedHandlers[0]({ payload: { id: "r1", version: 1, new: true } });
    await vi.waitFor(() => expect(mocks.relayListReceivedDocs).toHaveBeenCalledTimes(2));
    await vi.waitFor(() => expect(useAppStore.getState().receivedDocuments).toHaveLength(1));
    // A received document never refreshes the user's own library.
    expect(mocks.searchDocuments).toHaveBeenCalledTimes(searches);
    // A conflicting copy gets its own notice, not "shared with you".
    useAppStore.setState({ toasts: [] } as unknown as Parameters<typeof useAppStore.setState>[0]);
    mocks.receivedHandlers[0]({ payload: { id: "r1", version: 1, new: false, conflicting: true } });
    await vi.waitFor(() =>
      expect(JSON.stringify(useAppStore.getState().toasts)).toContain(
        "arrived with content that differs",
      ),
    );
  });

  it("reads \"Shared with me\" again when the contacts change, so trust is never stale", async () => {
    type SetState = Parameters<typeof useAppStore.setState>[0];
    const withContacts = (contacts: unknown[]) =>
      ({ relayStatus: { teams: { contacts } } }) as unknown as SetState;
    useAppStore.setState(withContacts([{ id: "c1", verified_by: "compared" }]));
    await renderUi(<Probe />);
    await vi.waitFor(() => expect(mocks.relayListReceivedDocs).toHaveBeenCalledTimes(1));
    // An unrelated store change does not read again.
    useAppStore.setState({ toasts: [] } as unknown as SetState);
    // A refusal lands: the list (and the open detail) is read again.
    useAppStore.setState(withContacts([{ id: "c1", verified_by: "compared", refused: true }]));
    await vi.waitFor(() => expect(mocks.relayListReceivedDocs).toHaveBeenCalledTimes(2));
    useAppStore.setState({ relayStatus: null } as unknown as SetState);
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
    // One subscription each for document-changed and document-received.
    await vi.waitFor(() => expect(mocks.unlisten).toHaveBeenCalledTimes(2));
    expect(mocks.listen).toHaveBeenCalledTimes(2);
  });
});
