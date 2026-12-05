import { useEffect, type Dispatch, type RefObject, type SetStateAction } from "react";
import { useAppStore } from "../../../stores/useAppStore";

/**
 * Add `text` to a composer draft without losing it: an empty draft
 * becomes `text`; otherwise `text` follows the draft after a blank line.
 */
export function appendToComposerDraft(draft: string, text: string): string {
  if (!draft.trim()) return text;
  return `${draft.trimEnd()}\n\n${text}`;
}

/**
 * Consume `chatInputAppend` (set by the right rail's "Commit…"): add it
 * to whatever the composer holds, then focus the textarea with the cursor
 * at the end so the user reviews it before sending.
 *
 * The request is a prompt, so the composer returns to prompt mode, as the
 * rollback prefill does: a shell-mode draft stays as plain text ahead of it
 * instead of the request being run as a shell command.
 */
export function useComposerAppend(
  setChatInput: Dispatch<SetStateAction<string>>,
  setComposerMode: (mode: "prompt") => void,
  textareaRef: RefObject<HTMLTextAreaElement | null>,
): void {
  const chatInputAppend = useAppStore((s) => s.chatInputAppend);
  const setChatInputAppend = useAppStore((s) => s.setChatInputAppend);
  useEffect(() => {
    if (!chatInputAppend) return;
    const text = chatInputAppend;
    setChatInputAppend(null);
    setComposerMode("prompt");
    setChatInput((prev) => appendToComposerDraft(prev, text));
    requestAnimationFrame(() => {
      const ta = textareaRef.current;
      if (ta) {
        ta.focus();
        ta.selectionStart = ta.selectionEnd = ta.value.length;
      }
    });
  }, [chatInputAppend, setChatInputAppend, setChatInput, setComposerMode, textareaRef]);
}
