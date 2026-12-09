// @vitest-environment happy-dom

import { act, useEffect } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import type { DocumentSearchHit } from "../../../types/documents";
import { cleanupUi, renderUi } from "../../ui/test-render";
import { DOCUMENT_MENTION_DEBOUNCE_MS, useDocumentMentions } from "./useDocumentMentions";

const mocks = vi.hoisted(() => ({
  searchDocuments: vi.fn<(q: { query?: string | null }) => Promise<DocumentSearchHit[]>>(),
}));
vi.mock("../../../services/tauri/documents", () => ({ searchDocuments: mocks.searchDocuments }));

function titled(title: string): DocumentSearchHit {
  return { document: { title } } as DocumentSearchHit;
}

const seenRef: { current: string[] } = { current: [] };
function Probe({ query }: { query: string | null }) {
  const titles = useDocumentMentions(query, false).map((h) => h.document.title);
  useEffect(() => {
    seenRef.current = titles;
  });
  return null;
}

describe("useDocumentMentions", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    mocks.searchDocuments.mockReset();
    useAppStore.setState({ documentsAvailability: { available: true, reason: null } });
    seenRef.current = [];
  });
  afterEach(async () => {
    await cleanupUi();
    vi.useRealTimers();
  });

  it("searches once after typing pauses, and drops an answer for an older query", async () => {
    let resolveOld: (hits: DocumentSearchHit[]) => void = () => {};
    mocks.searchDocuments
      .mockImplementationOnce(() => new Promise((r) => (resolveOld = r)))
      .mockImplementationOnce(async () => [titled("Plan new")]);

    const { rerender } = await renderUi(<Probe query="pl" />);
    await act(async () => vi.advanceTimersByTime(DOCUMENT_MENTION_DEBOUNCE_MS + 1));
    await rerender(<Probe query="pla" />);
    await rerender(<Probe query="plan" />);
    await act(async () => vi.advanceTimersByTime(DOCUMENT_MENTION_DEBOUNCE_MS + 1));
    // "pla" never searched; "pl" and "plan" did.
    expect(mocks.searchDocuments.mock.calls.map(([q]) => q.query)).toEqual(["pl", "plan"]);
    expect(seenRef.current).toEqual(["Plan new"]);
    await act(async () => resolveOld([titled("Plan old")]));
    expect(seenRef.current).toEqual(["Plan new"]);
  });

  it("keeps the previous results while the current query is searching", async () => {
    let resolveNext: (hits: DocumentSearchHit[]) => void = () => {};
    mocks.searchDocuments
      .mockImplementationOnce(async () => [titled("Plan alpha"), titled("Plan beta")])
      .mockImplementationOnce(() => new Promise((r) => (resolveNext = r)));

    const { rerender } = await renderUi(<Probe query="plan" />);
    await act(async () => vi.advanceTimersByTime(DOCUMENT_MENTION_DEBOUNCE_MS + 1));
    expect(seenRef.current).toEqual(["Plan alpha", "Plan beta"]);

    // Typing on: the picker keeps what still matches instead of closing.
    await rerender(<Probe query="plan b" />);
    expect(seenRef.current).toEqual(["Plan beta"]);
    await act(async () => vi.advanceTimersByTime(DOCUMENT_MENTION_DEBOUNCE_MS + 1));
    expect(seenRef.current).toEqual(["Plan beta"]);

    await act(async () => resolveNext([titled("Plan beta"), titled("Plan b2")]));
    expect(seenRef.current).toEqual(["Plan beta", "Plan b2"]);
  });

  it("does not search outside a mention", async () => {
    await renderUi(<Probe query={null} />);
    await act(async () => vi.advanceTimersByTime(DOCUMENT_MENTION_DEBOUNCE_MS * 4));
    expect(mocks.searchDocuments).not.toHaveBeenCalled();
  });
});
