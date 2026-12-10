import { useCallback, type RefObject } from "react";
import i18n from "../../../i18n";
import { useAppStore } from "../../../stores/useAppStore";
import type { DocumentSearchHit } from "../../../types/documents";
import { DocumentMentionOptions } from "./DocumentMentionOptions";
import { useDocumentMentions } from "./useDocumentMentions";

/** The `@`-query's text removed from the composer, and where the caret goes. */
export function removeMentionToken(
  text: string,
  cursorPos: number,
): { text: string; cursor: number } {
  const before = text.slice(0, cursorPos);
  const atIndex = before.lastIndexOf("@");
  if (atIndex === -1) return { text, cursor: cursorPos };
  return { text: before.slice(0, atIndex) + text.slice(cursorPos), cursor: atIndex };
}

/**
 * The documents half of the `@` picker. Choosing a document removes the typed
 * `@query` and adds a pill (id, title, current version, no quote) to the
 * session's composer; nothing is inserted into the text.
 */
export function useDocumentMentionPicker({
  sessionId,
  mentionQuery,
  isRemote,
  chatInput,
  cursorPos,
  setChatInput,
  setCursorPos,
  textareaRef,
}: {
  sessionId: string;
  mentionQuery: string | null;
  isRemote: boolean;
  chatInput: string;
  cursorPos: number;
  setChatInput: (text: string) => void;
  setCursorPos: (pos: number) => void;
  textareaRef: RefObject<HTMLTextAreaElement | null>;
}) {
  const hits = useDocumentMentions(mentionQuery, isRemote);

  const select = useCallback(
    (hit: DocumentSearchHit) => {
      const store = useAppStore.getState();
      const result = store.addComposerDocRef(sessionId, {
        documentId: hit.document.id,
        title: hit.document.title,
        version: hit.document.current_version,
        quote: null,
      });
      if (result !== "added") {
        // Keep the typed `@query` and say why nothing was added.
        if (result === "full") store.addToast(i18n.t("documents:ask.too_many"));
        else if (result === "duplicate") store.addToast(i18n.t("documents:ask.already_attached"));
        return;
      }
      const next = removeMentionToken(chatInput, cursorPos);
      setChatInput(next.text);
      setCursorPos(next.cursor);
      requestAnimationFrame(() => {
        const ta = textareaRef.current;
        if (ta) {
          ta.selectionStart = ta.selectionEnd = next.cursor;
          ta.focus();
        }
      });
    },
    [sessionId, chatInput, cursorPos, setChatInput, setCursorPos, textareaRef],
  );

  /** Selects the document at `index` among the documents; false if none. */
  const selectAt = (index: number): boolean => {
    const hit = hits[index];
    if (!hit) return false;
    select(hit);
    return true;
  };

  const renderOptions = (firstIndex: number, selectedIndex: number, onHover: (i: number) => void) =>
    hits.length === 0 ? undefined : (
      <DocumentMentionOptions
        hits={hits}
        firstIndex={firstIndex}
        selectedIndex={selectedIndex}
        onSelect={select}
        onHover={onHover}
      />
    );

  return { count: hits.length, selectAt, renderOptions };
}
