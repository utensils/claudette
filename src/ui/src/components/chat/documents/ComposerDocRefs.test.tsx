// @vitest-environment happy-dom

// The composer with document pills and document `@`-mentions, mounted for
// real with only the Tauri IPC mocked.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "../../../i18n";
import { useAppStore } from "../../../stores/useAppStore";
import type { DocumentSearchHit } from "../../../types/documents";
import { cleanupUi, renderUi } from "../../ui/test-render";
import { ChatInputArea } from "../ChatInputArea";
import { DOC_REF_OPEN, parseMessageDocRefs } from "./docRefBlock";
import { DOCUMENT_MENTION_DEBOUNCE_MS } from "./useDocumentMentions";

const DOC = "3f1c2a4e-9b7d-4c1a-8e2f-0a1b2c3d4e5f";
const WS = "ws-1";
const A = "session-a";
const B = "session-b";

const FILES = [
  { path: "src/chat/ChatPanel.tsx", is_directory: false },
  { path: "src/chat/ChatInputArea.tsx", is_directory: false },
];

function hit(title: string, version: number): DocumentSearchHit {
  return {
    document: {
      id: DOC,
      title,
      description: "",
      tags: [],
      current_version: version,
      pinned: false,
      archived: false,
      provenance: {
        repository_id: null,
        repository_name: null,
        workspace_id: null,
        workspace_name: null,
        chat_session_id: null,
        chat_message_id: null,
        harness: null,
      },
      created_at: "2026-12-09T00:00:00Z",
      updated_at: "2026-12-09T00:00:00Z",
    },
    snippet: null,
    current: {
      repository_id: null,
      repository_name: null,
      workspace_id: null,
      workspace_name: null,
      chat_session_id: null,
      chat_message_id: null,
      harness: null,
    },
  };
}

const mocks = vi.hoisted(() => ({
  invoke: vi.fn<(cmd: string, args?: Record<string, unknown>) => Promise<unknown>>(),
  searchHits: [] as unknown[],
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }));

function Composer({ sessionId, onSend }: { sessionId: string; onSend: (c: string) => Promise<void> }) {
  return (
    <ChatInputArea
      onSend={onSend}
      onRunShellCommand={() => {}}
      onStop={() => {}}
      isRunning={false}
      workspaceEnvironmentPreparing={false}
      isRemote={false}
      hasQueuedMessages={false}
      selectedWorkspaceId={WS}
      sessionId={sessionId}
      repoId={undefined}
      projectPath={undefined}
      historyRef={{ current: {} }}
      historyIndexRef={{ current: -1 }}
      draftRef={{ current: "" }}
    />
  );
}

function textarea(container: HTMLElement): HTMLTextAreaElement {
  return container.querySelector("textarea[data-chat-input]") as HTMLTextAreaElement;
}

async function type(el: HTMLTextAreaElement, value: string) {
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
    setter.call(el, value);
    el.selectionStart = el.selectionEnd = value.length;
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function key(el: HTMLTextAreaElement, k: string) {
  await act(async () => {
    el.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true }));
  });
}

/** Lets the debounced document search run and settle. */
async function flushSearch() {
  await act(async () => {
    vi.advanceTimersByTime(DOCUMENT_MENTION_DEBOUNCE_MS + 1);
  });
  await act(async () => {
    await Promise.resolve();
  });
}

describe("composer document pills and mentions", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    mocks.searchHits = [];
    mocks.invoke.mockReset().mockImplementation(async (cmd) => {
      if (cmd === "list_workspace_files") return FILES;
      if (cmd === "documents_search") return mocks.searchHits;
      // Every other list the composer loads (slash commands, pinned
      // prompts, session directories) starts empty.
      return [];
    });
    useAppStore.setState({
      composerDocRefs: {},
      chatDrafts: {},
      pendingAttachmentsBySession: {},
      documentsAvailability: { available: true, reason: null },
    });
  });

  afterEach(async () => {
    await cleanupUi();
    vi.useRealTimers();
  });

  it("completes files exactly as before while documents are offered after them", async () => {
    mocks.searchHits = [hit("Chat latency report", 4)];
    const onSend = vi.fn(async () => {});
    const { container } = await renderUi(<Composer sessionId={A} onSend={onSend} />);
    const ta = textarea(container);
    await type(ta, "@Chat");
    await flushSearch();

    const options = [...container.querySelectorAll('[role="option"]')];
    expect(options.map((o) => o.textContent)).toEqual([
      "@src/chat/ChatPanel.tsx",
      "@src/chat/ChatInputArea.tsx",
      expect.stringContaining("Chat latency report"),
    ]);

    // Enter at index 0 still inserts the first file.
    await key(ta, "Enter");
    expect(ta.value).toBe("@src/chat/ChatPanel.tsx ");
    expect(onSend).not.toHaveBeenCalled();
    expect(useAppStore.getState().composerDocRefs[A]).toBeUndefined();
  });

  it("adds a mention pill with id, title and current version, and removes the typed query", async () => {
    mocks.searchHits = [hit("Release plan", 7)];
    const { container } = await renderUi(<Composer sessionId={A} onSend={vi.fn(async () => {})} />);
    const ta = textarea(container);
    await type(ta, "see @Release");
    await flushSearch();
    // No file matches "Release"; the document is the only option.
    await key(ta, "Enter");
    expect(ta.value).toBe("see ");
    expect(useAppStore.getState().composerDocRefs[A]).toMatchObject([
      { documentId: DOC, title: "Release plan", version: 7, quote: null },
    ]);
    expect(container.querySelectorAll('[data-testid="doc-ref-pill"]')).toHaveLength(1);
  });

  it("offers a document only when its title matches, so Enter still sends", async () => {
    // The library search also matches body text; a body-only hit is not offered.
    mocks.searchHits = [hit("Quarterly numbers", 1)];
    const onSend = vi.fn(async (_content: string) => {});
    const { container } = await renderUi(<Composer sessionId={A} onSend={onSend} />);
    const ta = textarea(container);
    await type(ta, "@latency");
    await flushSearch();
    expect(container.querySelector('[role="option"]')).toBeNull();
    await key(ta, "Enter");
    expect(onSend).toHaveBeenCalledWith("@latency", undefined, undefined);
  });

  it("offers no documents when they are unavailable", async () => {
    useAppStore.setState({ documentsAvailability: { available: false, reason: "unsupported_platform" } });
    mocks.searchHits = [hit("Chat latency report", 4)];
    const { container } = await renderUi(<Composer sessionId={A} onSend={vi.fn(async () => {})} />);
    await type(textarea(container), "@Chat");
    await flushSearch();
    expect(mocks.invoke.mock.calls.some(([cmd]) => cmd === "documents_search")).toBe(false);
    expect(container.querySelector('[data-testid="document-mention-option"]')).toBeNull();
  });

  it("sends the pills as blocks after the text, then clears them", async () => {
    const s = useAppStore.getState();
    s.addComposerDocRef(A, { documentId: DOC, title: "Plan", version: 2, quote: "840 ms" });
    const onSend = vi.fn(async (_content: string) => {});
    const { container } = await renderUi(<Composer sessionId={A} onSend={onSend} />);
    const ta = textarea(container);
    await type(ta, "Is that production?");
    await key(ta, "Enter");

    const sent = onSend.mock.calls[0]![0];
    expect(sent.startsWith(`Is that production?\n\n${DOC_REF_OPEN}`)).toBe(true);
    expect(parseMessageDocRefs(sent)).toEqual({
      text: "Is that production?",
      refs: [{ documentId: DOC, title: "Plan", version: 2, quote: "840 ms" }],
    });
    expect(useAppStore.getState().composerDocRefs[A]).toBeUndefined();
    expect(container.querySelector('[data-testid="doc-ref-pill"]')).toBeNull();
  });

  it("keeps the pills in the composer for a slash command", async () => {
    useAppStore
      .getState()
      .addComposerDocRef(A, { documentId: DOC, title: "Plan", version: 2, quote: "q" });
    const onSend = vi.fn(async (_content: string) => {});
    const { container } = await renderUi(<Composer sessionId={A} onSend={onSend} />);
    const ta = textarea(container);
    await type(ta, "/compact now");
    await key(ta, "Escape");
    await key(ta, "Enter");
    expect(onSend.mock.calls.at(-1)?.[0]).toBe("/compact now");
    expect(useAppStore.getState().composerDocRefs[A]).toHaveLength(1);
  });

  it("sends pills with no typed text", async () => {
    useAppStore
      .getState()
      .addComposerDocRef(A, { documentId: DOC, title: "Plan", version: 2, quote: "q" });
    const onSend = vi.fn(async (_content: string) => {});
    const { container } = await renderUi(<Composer sessionId={A} onSend={onSend} />);
    await key(textarea(container), "Enter");
    expect(parseMessageDocRefs(onSend.mock.calls[0]![0]).refs).toHaveLength(1);
  });

  it("removes one pill at a time", async () => {
    const s = useAppStore.getState();
    s.addComposerDocRef(A, { documentId: DOC, title: "Plan", version: 2, quote: "one" });
    s.addComposerDocRef(A, { documentId: DOC, title: "Plan", version: 2, quote: "two" });
    const { container } = await renderUi(<Composer sessionId={A} onSend={vi.fn(async () => {})} />);
    const remove = container.querySelectorAll<HTMLButtonElement>('[data-testid="doc-ref-pill"] button[aria-label]');
    await act(async () => remove[0]!.click());
    expect(useAppStore.getState().composerDocRefs[A]?.map((r) => r.quote)).toEqual(["two"]);
  });

  it("keeps each session's pills across a session switch and a remount (draft restore)", async () => {
    const s = useAppStore.getState();
    s.addComposerDocRef(A, { documentId: DOC, title: "Plan", version: 2, quote: "for A" });
    s.addComposerDocRef(B, { documentId: DOC, title: "Plan", version: 2, quote: "for B" });
    const onSend = vi.fn(async () => {});
    const { container, rerender } = await renderUi(<Composer sessionId={A} onSend={onSend} />);
    const quotes = () =>
      [...container.querySelectorAll('[data-testid="doc-ref-pill"]')].map((p) => p.textContent);
    expect(quotes()).toEqual([expect.stringContaining("for A")]);
    await rerender(<Composer sessionId={B} onSend={onSend} />);
    expect(quotes()).toEqual([expect.stringContaining("for B")]);
    await cleanupUi();
    const again = await renderUi(<Composer sessionId={A} onSend={onSend} />);
    expect(
      [...again.container.querySelectorAll('[data-testid="doc-ref-pill"]')].map((p) => p.textContent),
    ).toEqual([expect.stringContaining("for A")]);
  });

  it("turns a rolled-back message's blocks back into pills", async () => {
    const { container } = await renderUi(<Composer sessionId={A} onSend={vi.fn(async () => {})} />);
    const { composeMessageWithDocRefs } = await import("./docRefBlock");
    const content = composeMessageWithDocRefs("again?", [
      { documentId: DOC, title: "Plan", version: 2, quote: "q" },
    ]);
    await act(async () => useAppStore.getState().setChatInputPrefill(content));
    await act(async () => {
      await new Promise((r) => requestAnimationFrame(() => r(null)));
    });
    expect(textarea(container).value).toBe("again?");
    expect(useAppStore.getState().composerDocRefs[A]).toHaveLength(1);
  });
});
