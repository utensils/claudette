import { useCallback, useEffect, useMemo, useRef } from "react";
import type { TFunction } from "i18next";
import { useAppStore } from "../../../stores/useAppStore";
import {
  expandPastedTextTokens,
  findActivePastedTokenRanges,
  findAtomicDeleteTokenRange,
  shouldCollapsePastedText,
  type PastedTextBlock,
} from "./pastedText";

const EMPTY_BLOCKS: readonly PastedTextBlock[] = [];
/** Window after Cmd/Ctrl+Shift+V during which the next paste bypasses collapsing. */
const BYPASS_COLLAPSE_WINDOW_MS = 500;

/**
 * Manages collapsing large plain-text pastes into inline tokens inside the chat
 * composer, atomic Backspace/Delete removal of tokens, Cmd/Ctrl+Shift+V raw
 * paste bypass, and in-place expansion when the message is sent.
 */
export function useComposerPastedText({
  sessionId,
  composerMode,
  chatInput,
  setChatInput,
  setCursorPos,
  textareaRef,
  onAttachmentPaste,
  t,
}: {
  sessionId: string;
  composerMode: "prompt" | "shell";
  chatInput: string;
  setChatInput: React.Dispatch<React.SetStateAction<string>>;
  setCursorPos: React.Dispatch<React.SetStateAction<number>>;
  textareaRef: React.RefObject<HTMLTextAreaElement | null>;
  onAttachmentPaste: (e: React.ClipboardEvent) => void;
  t: TFunction<"chat">;
}) {
  const blocks = useAppStore(
    (s) => s.composerPastedTextBySession[sessionId]?.blocks ?? EMPTY_BLOCKS,
  );
  const bypassCollapseAtRef = useRef<number | null>(null);

  useEffect(() => {
    bypassCollapseAtRef.current = null;
  }, [sessionId]);

  const hasActiveTokens = useMemo(
    () =>
      composerMode === "prompt" &&
      findActivePastedTokenRanges(chatInput, blocks).length > 0,
    [composerMode, chatInput, blocks],
  );

  const handlePaste = useCallback(
    (e: React.ClipboardEvent) => {
      // Attachments (images, PDFs, dropped files) keep priority.
      onAttachmentPaste(e);
      if (e.defaultPrevented) return;
      if (composerMode !== "prompt") return;

      const bypassAt = bypassCollapseAtRef.current;
      bypassCollapseAtRef.current = null;
      if (bypassAt !== null && Date.now() - bypassAt <= BYPASS_COLLAPSE_WINDOW_MS) {
        return;
      }

      const rawText = e.clipboardData?.getData("text/plain") ?? "";
      if (!rawText || !shouldCollapsePastedText(rawText)) return;

      e.preventDefault();
      const block = useAppStore.getState().addComposerPastedText(sessionId, rawText, {
        lines: (index, count) =>
          t("pasted_text_token_lines", {
            index,
            count,
            defaultValue: "[Pasted text #{{index}} +{{count}} lines]",
          }),
        chars: (index, count) =>
          t("pasted_text_token_chars", {
            index,
            count,
            defaultValue: "[Pasted text #{{index}} · {{count}} chars]",
          }),
      });

      const ta = textareaRef.current;
      const start = ta?.selectionStart ?? chatInput.length;
      const end = ta?.selectionEnd ?? start;
      const nextText =
        chatInput.slice(0, start) + block.token + chatInput.slice(end);
      const nextCursor = start + block.token.length;

      setChatInput(nextText);
      setCursorPos(nextCursor);
      requestAnimationFrame(() => {
        const el = textareaRef.current;
        if (el) {
          el.selectionStart = el.selectionEnd = nextCursor;
          el.focus();
        }
      });
    },
    [
      onAttachmentPaste,
      composerMode,
      sessionId,
      chatInput,
      setChatInput,
      setCursorPos,
      textareaRef,
      t,
    ],
  );

  /**
   * Returns true if the keydown event was handled (atomic token deletion).
   * Also records Cmd/Ctrl+Shift+V so the upcoming paste inserts raw text.
   */
  const handleKeyDown = useCallback(
    (e: React.KeyboardEvent): boolean => {
      if (
        (e.metaKey || e.ctrlKey) &&
        e.shiftKey &&
        !e.altKey &&
        e.key.toLowerCase() === "v"
      ) {
        bypassCollapseAtRef.current = Date.now();
        return false;
      }

      if (composerMode !== "prompt" || blocks.length === 0) return false;
      if (e.key !== "Backspace" && e.key !== "Delete") return false;
      if (e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return false;

      const ta = textareaRef.current;
      if (!ta) return false;
      const start = ta.selectionStart ?? 0;
      const end = ta.selectionEnd ?? 0;
      if (start !== end) return false;

      const range = findAtomicDeleteTokenRange(chatInput, start, e.key, blocks);
      if (!range) return false;

      e.preventDefault();
      const nextText = chatInput.slice(0, range.start) + chatInput.slice(range.end);
      setChatInput(nextText);
      setCursorPos(range.start);
      requestAnimationFrame(() => {
        const el = textareaRef.current;
        if (el) {
          el.selectionStart = el.selectionEnd = range.start;
        }
      });
      return true;
    },
    [composerMode, blocks, chatInput, setChatInput, setCursorPos, textareaRef],
  );

  /** Expand active tokens in `text` and clear stored blocks for this session. */
  const expandAndClear = useCallback(
    (text: string): string => {
      const store = useAppStore.getState();
      const currentBlocks =
        store.composerPastedTextBySession[sessionId]?.blocks ?? EMPTY_BLOCKS;
      const expanded = expandPastedTextTokens(text, currentBlocks);
      store.clearComposerPastedTexts(sessionId);
      return expanded;
    },
    [sessionId],
  );

  const clear = useCallback(() => {
    useAppStore.getState().clearComposerPastedTexts(sessionId);
  }, [sessionId]);

  return {
    blocks,
    hasActiveTokens,
    handlePaste,
    handleKeyDown,
    expandAndClear,
    clear,
  };
}
