// @vitest-environment happy-dom

import { act, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import type { TFunction } from "i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import { useComposerPastedText } from "./useComposerPastedText";
import { renderComposerHighlightContent } from "./ComposerHighlightOverlay";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

const mockT = ((key: string, opts?: Record<string, unknown>) => {
  if (key === "pasted_text_token_lines") {
    return `[Pasted text #${String(opts?.index)} +${String(opts?.count)} lines]`;
  }
  if (key === "pasted_text_token_chars") {
    return `[Pasted text #${String(opts?.index)} · ${String(opts?.count)} chars]`;
  }
  return key;
}) as unknown as TFunction<"chat">;

let root: Root | null = null;
let container: HTMLDivElement | null = null;

function TestComposer({
  sessionId,
  mode = "prompt",
  initial = "",
  onAttachmentPaste = () => {},
  onSend = () => {},
}: {
  sessionId: string;
  mode?: "prompt" | "shell";
  initial?: string;
  onAttachmentPaste?: (e: React.ClipboardEvent) => void;
  onSend?: (expanded: string) => void;
}) {
  const [chatInput, setChatInput] = useState(initial);
  const [, setCursorPos] = useState(initial.length);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const pasted = useComposerPastedText({
    sessionId,
    composerMode: mode,
    chatInput,
    setChatInput,
    setCursorPos,
    textareaRef,
    onAttachmentPaste,
    t: mockT,
  });

  return (
    <div>
      {pasted.hasActiveTokens && (
        <div data-testid="overlay">
          {renderComposerHighlightContent(chatInput, {
            pastedBlocks: pasted.blocks,
            ultrathinkStyles: {
              ultrathinkChar: "u",
              ultrathinkCharAnimated: "ua",
            },
          })}
        </div>
      )}
      <textarea
        ref={textareaRef}
        value={chatInput}
        onChange={(e) => setChatInput(e.target.value)}
        onPaste={pasted.handlePaste}
        onKeyDown={(e) => {
          pasted.handleKeyDown(e);
        }}
      />
      <button
        type="button"
        data-testid="send"
        onClick={() => onSend(pasted.expandAndClear(chatInput))}
      />
    </div>
  );
}

function dispatchPaste(ta: HTMLTextAreaElement, text: string): Event {
  const event = new Event("paste", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "clipboardData", {
    value: {
      getData: (type: string) => (type === "text/plain" ? text : ""),
    },
  });
  act(() => {
    ta.dispatchEvent(event);
  });
  return event;
}

function dispatchKeyDown(
  ta: HTMLTextAreaElement,
  init: KeyboardEventInit,
): KeyboardEvent {
  const event = new KeyboardEvent("keydown", {
    bubbles: true,
    cancelable: true,
    ...init,
  });
  act(() => {
    ta.dispatchEvent(event);
  });
  return event;
}

const BIG_PASTE = Array.from({ length: 102 }, (_, i) => `line ${i + 1}`).join("\n");

beforeEach(() => {
  useAppStore.setState({ composerPastedTextBySession: {} });
});

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
});

async function mount(props: Parameters<typeof TestComposer>[0]): Promise<HTMLTextAreaElement> {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => root!.render(<TestComposer {...props} />));
  return container.querySelector("textarea")!;
}

describe("useComposerPastedText", () => {
  it("collapses large pastes into an inline token at the cursor and expands on send", async () => {
    const onSend = vi.fn();
    const ta = await mount({ sessionId: "s1", initial: "Explain:\n\nplease", onSend });
    ta.selectionStart = 9;
    ta.selectionEnd = 9;

    const event = dispatchPaste(ta, BIG_PASTE);
    expect(event.defaultPrevented).toBe(true);
    expect(ta.value).toBe("Explain:\n[Pasted text #1 +101 lines]\nplease");
    expect(container!.querySelector('[data-testid="overlay"]')?.textContent).toBe(
      "Explain:\n[Pasted text #1 +101 lines]\nplease",
    );

    const sendBtn = container!.querySelector<HTMLButtonElement>('[data-testid="send"]')!;
    act(() => {
      sendBtn.click();
    });
    expect(onSend).toHaveBeenCalledWith(`Explain:\n${BIG_PASTE}\nplease`);
    expect(useAppStore.getState().composerPastedTextBySession["s1"]).toBeUndefined();
  });

  it("lets short pastes and shell-mode pastes proceed normally", async () => {
    const ta = await mount({ sessionId: "s1" });
    const shortEvent = dispatchPaste(ta, "just two\nlines");
    expect(shortEvent.defaultPrevented).toBe(false);

    await act(async () => root!.render(<TestComposer sessionId="s1" mode="shell" />));
    const shellTa = container!.querySelector("textarea")!;
    const shellEvent = dispatchPaste(shellTa, BIG_PASTE);
    expect(shellEvent.defaultPrevented).toBe(false);
  });

  it("defers when attachment paste already handled the clipboard event", async () => {
    const onAttachmentPaste = vi.fn((e: React.ClipboardEvent) => {
      e.preventDefault();
    });
    const ta = await mount({ sessionId: "s1", onAttachmentPaste });
    const event = dispatchPaste(ta, BIG_PASTE);
    expect(onAttachmentPaste).toHaveBeenCalledTimes(1);
    expect(event.defaultPrevented).toBe(true);
    expect(ta.value).toBe("");
    expect(useAppStore.getState().composerPastedTextBySession["s1"]).toBeUndefined();
  });

  it("bypasses collapsing once after Cmd/Ctrl+Shift+V", async () => {
    const ta = await mount({ sessionId: "s1" });
    dispatchKeyDown(ta, { key: "v", metaKey: true, shiftKey: true });

    const rawEvent = dispatchPaste(ta, BIG_PASTE);
    expect(rawEvent.defaultPrevented).toBe(false);
    expect(useAppStore.getState().composerPastedTextBySession["s1"]).toBeUndefined();

    // Subsequent normal paste collapses again.
    const nextEvent = dispatchPaste(ta, BIG_PASTE);
    expect(nextEvent.defaultPrevented).toBe(true);
    expect(ta.value).toBe("[Pasted text #1 +101 lines]");
  });

  it("deletes an active token atomically on Backspace and Delete", async () => {
    const ta = await mount({ sessionId: "s1", initial: "A  B" });
    ta.selectionStart = 2;
    ta.selectionEnd = 2;
    dispatchPaste(ta, BIG_PASTE);
    expect(ta.value).toBe("A [Pasted text #1 +101 lines] B");

    // Backspace right after the token removes the entire token.
    const tokenEnd = 2 + "[Pasted text #1 +101 lines]".length;
    ta.selectionStart = tokenEnd;
    ta.selectionEnd = tokenEnd;
    const bs = dispatchKeyDown(ta, { key: "Backspace" });
    expect(bs.defaultPrevented).toBe(true);
    expect(ta.value).toBe("A  B");

    // Re-paste (#2) and remove with Delete right before the token.
    ta.selectionStart = 2;
    ta.selectionEnd = 2;
    dispatchPaste(ta, BIG_PASTE);
    expect(ta.value).toBe("A [Pasted text #2 +101 lines] B");

    ta.selectionStart = 2;
    ta.selectionEnd = 2;
    const del = dispatchKeyDown(ta, { key: "Delete" });
    expect(del.defaultPrevented).toBe(true);
    expect(ta.value).toBe("A  B");
  });
});
