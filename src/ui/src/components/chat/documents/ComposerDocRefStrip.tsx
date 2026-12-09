import { useCallback } from "react";
import { useAppStore } from "../../../stores/useAppStore";
import type { ComposerDocRef } from "../../../stores/slices/composerDocRefsSlice";
import { composeMessageWithDocRefs, parseMessageDocRefs } from "./docRefBlock";
import { DocRefPillList } from "./DocRefPill";
import styles from "./DocRefPill.module.css";

const NONE: ComposerDocRef[] = [];

/** The session's document pills and what the composer needs from them. */
export function useComposerDocRefs(sessionId: string) {
  const refs = useAppStore((s) => s.composerDocRefs[sessionId] ?? NONE);
  /** The message to send: the typed text plus one block per pill. Clears the
   *  session's pills. */
  const consume = useCallback(
    (text: string) =>
      composeMessageWithDocRefs(text, useAppStore.getState().takeComposerDocRefs(sessionId)),
    [sessionId],
  );
  /** A sent message coming back into the composer (rollback): its blocks
   *  become the session's pills again and only the typed text is returned.
   *  Text without blocks is returned unchanged and the pills are kept. */
  const restore = useCallback(
    (content: string) => {
      const parsed = parseMessageDocRefs(content);
      if (parsed.refs.length === 0) return content;
      useAppStore.getState().setComposerDocRefs(sessionId, parsed.refs);
      return parsed.text;
    },
    [sessionId],
  );
  return { count: refs.length, consume, restore };
}

/** The pills above the composer's text box, each with a remove button. */
export function ComposerDocRefStrip({ sessionId }: { sessionId: string }) {
  const refs = useAppStore((s) => s.composerDocRefs[sessionId] ?? NONE);
  const remove = useAppStore((s) => s.removeComposerDocRef);
  const openDocumentPane = useAppStore((s) => s.openDocumentPane);
  return (
    <DocRefPillList
      refs={refs}
      className={styles.composerStrip}
      onRemove={(i) => {
        const ref = refs[i];
        if (ref) remove(sessionId, ref.key);
      }}
      onOpen={(ref) => openDocumentPane(ref.documentId, ref.quote === null ? null : ref.version)}
    />
  );
}
