// @vitest-environment happy-dom

// The composer with document pills and document `@`-mentions, mounted for
// real with only the Tauri IPC mocked.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import type { DocumentSearchHit } from "../../../types/documents";
import { cleanupUi, renderUi } from "../../ui/test-render";
import { ChatInputArea } from "../ChatInputArea";
import i18n from "../../../i18n";
import {
  composeMessageWithDocRefs,
  DOC_REF_OPEN,
  MAX_DOC_REFS_PER_MESSAGE,
  parseMessageDocRefs,
} from "./docRefBlock";
import { parseMessageRefs } from "./composerRefs";
import { DOCUMENT_MENTION_DEBOUNCE_MS } from "./useDocumentMentions";
import { DRAFT_LIFECYCLE } from "../../documents/lifecycleFixture";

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
      ...DRAFT_LIFECYCLE,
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

const historyRef: { current: Record<string, string[]> } = { current: {} };
const historyIndexRef = { current: -1 };
const draftRef = { current: "" };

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
      historyRef={historyRef}
      historyIndexRef={historyIndexRef}
      draftRef={draftRef}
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

async function key(el: HTMLTextAreaElement, k: string, init: KeyboardEventInit = {}) {
  await act(async () => {
    el.dispatchEvent(
      new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true, ...init }),
    );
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
    historyRef.current = {};
    historyIndexRef.current = -1;
    draftRef.current = "";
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
      toasts: [],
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

  it("sends a Choose pill with the note, shows it in the composer, then clears it", async () => {
    useAppStore.getState().addComposerChoice(A, {
      optionId: "B",
      optionName: "Catch up once",
      caption: "Missed runs · three options",
    });
    const onSend = vi.fn(async (_content: string) => {});
    const { container } = await renderUi(<Composer sessionId={A} onSend={onSend} />);
    expect(container.querySelector('[data-testid="choice-ref-pill"]')?.textContent).toContain(
      "Catch up once",
    );
    const ta = textarea(container);
    expect(ta.placeholder).toBe("Add a note, or press Return to send");
    await type(ta, "behind a setting");
    await key(ta, "Enter");
    const sent = onSend.mock.calls[0]![0];
    expect(parseMessageRefs(sent)).toEqual({
      text: "behind a setting",
      refs: [expect.objectContaining({ optionId: "B", optionName: "Catch up once" })],
    });
    expect(useAppStore.getState().composerDocRefs[A]).toBeUndefined();
  });

  it("words the held-back note for a mix of documents and choices", async () => {
    const s = useAppStore.getState();
    s.addComposerDocRef(A, { documentId: DOC, title: "Plan", version: 2, quote: "q" });
    s.addComposerChoice(A, { optionId: "B", optionName: "n", caption: "c" });
    const { container } = await renderUi(<Composer sessionId={A} onSend={vi.fn(async () => {})} />);
    expect(container.querySelector('[role="list"]')?.getAttribute("aria-label")).toBe(
      "References in this message",
    );
    await type(textarea(container), "/compact");
    await key(textarea(container), "Escape");
    expect(container.querySelector('[data-testid="doc-ref-held-note"]')?.textContent).toBe(
      "Documents and choices aren't sent with commands. They stay here for your next message.",
    );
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
  it("sends pills with a prompt that starts with a path, not a command", async () => {
    useAppStore
      .getState()
      .addComposerDocRef(A, { documentId: DOC, title: "Plan", version: 2, quote: "q" });
    const onSend = vi.fn(async (_content: string) => {});
    const { container } = await renderUi(<Composer sessionId={A} onSend={onSend} />);
    const ta = textarea(container);
    await type(ta, "/Users/me/a.ts why does this fail?");
    expect(container.querySelector('[data-testid="doc-ref-held-note"]')).toBeNull();
    await key(ta, "Escape");
    await key(ta, "Enter");
    expect(parseMessageDocRefs(onSend.mock.calls[0]![0])).toMatchObject({
      text: "/Users/me/a.ts why does this fail?",
      refs: [{ quote: "q" }],
    });
  });

  it("says the pills wait while a command is typed and after it is sent", async () => {
    useAppStore
      .getState()
      .addComposerDocRef(A, { documentId: DOC, title: "Plan", version: 2, quote: "q" });
    const onSend = vi.fn(async (_content: string) => {});
    const { container } = await renderUi(<Composer sessionId={A} onSend={onSend} />);
    const ta = textarea(container);
    const note = () => container.querySelector('[data-testid="doc-ref-held-note"]');
    expect(note()).toBeNull();
    await type(ta, "@add-dir ../other");
    expect(note()).not.toBeNull();
    await key(ta, "Escape");
    await key(ta, "Enter");
    expect(onSend.mock.calls.at(-1)?.[0]).toBe("@add-dir ../other");
    expect(useAppStore.getState().composerDocRefs[A]).toHaveLength(1);
    expect(note()).not.toBeNull();
  });

  it("keeps the typed @query and says why when the composer is full", async () => {
    const s = useAppStore.getState();
    for (let i = 0; i < MAX_DOC_REFS_PER_MESSAGE; i++) {
      s.addComposerDocRef(A, { documentId: DOC, title: "Plan", version: 2, quote: `q${i}` });
    }
    mocks.searchHits = [hit("Release plan", 7)];
    const { container } = await renderUi(<Composer sessionId={A} onSend={vi.fn(async () => {})} />);
    const ta = textarea(container);
    await type(ta, "see @Release");
    await flushSearch();
    await key(ta, "Enter");
    expect(ta.value).toBe("see @Release");
    expect(useAppStore.getState().composerDocRefs[A]).toHaveLength(MAX_DOC_REFS_PER_MESSAGE);
    expect(useAppStore.getState().toasts.map((t) => t.message)).toEqual([
      i18n.t("documents:ask.too_many"),
    ]);
  });

  it("keeps the typed @query and says why when the document is already attached", async () => {
    useAppStore
      .getState()
      .addComposerDocRef(A, { documentId: DOC, title: "Release plan", version: 7, quote: null });
    mocks.searchHits = [hit("Release plan", 7)];
    const { container } = await renderUi(<Composer sessionId={A} onSend={vi.fn(async () => {})} />);
    const ta = textarea(container);
    await type(ta, "see @Release");
    await flushSearch();
    await key(ta, "Enter");
    expect(ta.value).toBe("see @Release");
    expect(useAppStore.getState().composerDocRefs[A]).toHaveLength(1);
    expect(useAppStore.getState().toasts.map((t) => t.message)).toEqual([
      i18n.t("documents:ask.already_attached"),
    ]);
  });

  it("shows bidi and invisible controls by name in the pill but sends them exactly", async () => {
    const cp = (...points: number[]) => String.fromCodePoint(...points);
    const title = `Plan${cp(0x202e)}fdp.exe`;
    const quote = `a${cp(0x2066)}b${cp(0x2067)}c${cp(0x2068)}d${cp(0x2069)}e${cp(0x200e)}f${cp(0x200f)}g${cp(0x200b)}h`;
    useAppStore.getState().addComposerDocRef(A, { documentId: DOC, title, version: 2, quote });
    const onSend = vi.fn(async (_content: string) => {});
    const { container } = await renderUi(<Composer sessionId={A} onSend={onSend} />);
    const pill = container.querySelector('[data-testid="doc-ref-pill"]') as HTMLElement;
    const shown = `${pill.textContent} ${pill.getAttribute("title")}`;
    for (const name of ["202E", "2066", "2067", "2068", "2069", "200E", "200F", "200B"]) {
      expect(shown).toContain(`U+${name}`);
    }
    for (const point of [0x202e, 0x2066, 0x2069, 0x200e, 0x200f, 0x200b]) {
      expect(shown).not.toContain(cp(point));
    }
    expect(pill.querySelectorAll("bdi").length).toBeGreaterThan(0);

    await key(textarea(container), "Enter");
    expect(parseMessageDocRefs(onSend.mock.calls[0]![0]).refs).toEqual([
      { documentId: DOC, title, version: 2, quote },
    ]);
  });

  it("recalls a sent message as typed text plus pills, and returns to the draft's pills", async () => {
    const s = useAppStore.getState();
    s.addComposerDocRef(A, { documentId: DOC, title: "Plan", version: 2, quote: "sent" });
    // As ChatPanel does: history keeps the composed message, blocks included.
    const onSend = vi.fn(async (content: string) => {
      (historyRef.current[A] ??= []).push(content);
    });
    const { container } = await renderUi(<Composer sessionId={A} onSend={onSend} />);
    const ta = textarea(container);
    await type(ta, "first");
    await key(ta, "Enter");
    expect(parseMessageDocRefs(onSend.mock.calls[0]![0]).refs).toHaveLength(1);

    useAppStore
      .getState()
      .addComposerDocRef(A, { documentId: DOC, title: "Plan", version: 2, quote: "draft" });
    await type(ta, "draft text");
    await key(ta, "ArrowUp", { shiftKey: true });
    expect(ta.value).toBe("first");
    expect(ta.value).not.toContain(DOC_REF_OPEN);
    expect(useAppStore.getState().composerDocRefs[A]?.map((r) => r.quote)).toEqual(["sent"]);

    await key(ta, "ArrowDown", { shiftKey: true });
    expect(ta.value).toBe("draft text");
    expect(useAppStore.getState().composerDocRefs[A]?.map((r) => r.quote)).toEqual(["draft"]);
  });

  it("merges a rolled-back message's pills with the ones already in the composer", async () => {
    const s = useAppStore.getState();
    s.addComposerDocRef(A, { documentId: DOC, title: "Plan", version: 2, quote: "kept" });
    for (let i = 0; i < MAX_DOC_REFS_PER_MESSAGE - 2; i++) {
      s.addComposerDocRef(A, { documentId: DOC, title: "Plan", version: 2, quote: `w${i}` });
    }
    const { container } = await renderUi(<Composer sessionId={A} onSend={vi.fn(async () => {})} />);
    const content = composeMessageWithDocRefs("again?", [
      { documentId: DOC, title: "Plan", version: 2, quote: "kept" },
      { documentId: DOC, title: "Plan", version: 2, quote: "new one" },
      { documentId: DOC, title: "Plan", version: 2, quote: "over the cap" },
    ]);
    await act(async () => useAppStore.getState().setChatInputPrefill(content));
    await act(async () => {
      await new Promise((r) => requestAnimationFrame(() => r(null)));
    });
    expect(textarea(container).value).toBe("again?");
    const quotes = useAppStore.getState().composerDocRefs[A]!.map((r) => r.quote);
    expect(quotes).toHaveLength(MAX_DOC_REFS_PER_MESSAGE);
    expect(quotes[0]).toBe("kept");
    expect(quotes.filter((q) => q === "kept")).toHaveLength(1);
    expect(quotes.at(-1)).toBe("new one");
    expect(quotes).not.toContain("over the cap");
  });
});
