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
 */
export function useComposerAppend(
  setChatInput: Dispatch<SetStateAction<string>>,
  textareaRef: RefObject<HTMLTextAreaElement | null>,
): void {
  const chatInputAppend = useAppStore((s) => s.chatInputAppend);
  const setChatInputAppend = useAppStore((s) => s.setChatInputAppend);
  useEffect(() => {
    if (!chatInputAppend) return;
    const text = chatInputAppend;
    setChatInputAppend(null);
    setChatInput((prev) => appendToComposerDraft(prev, text));
    requestAnimationFrame(() => {
      const ta = textareaRef.current;
      if (ta) {
        ta.focus();
        ta.selectionStart = ta.selectionEnd = ta.value.length;
      }
    });
  }, [chatInputAppend, setChatInputAppend, setChatInput, textareaRef]);
}
