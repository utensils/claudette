import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { SlashCommand } from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import type { ComposerDocRef } from "../../../stores/slices/composerDocRefsSlice";
import { composeMessageWithDocRefs, parseMessageDocRefs, type DocRef } from "./docRefBlock";
import { holdsDocRefsBack } from "./docRefSendPolicy";
import { DocRefPillList } from "./DocRefPill";
import styles from "./DocRefPill.module.css";

const NONE: ComposerDocRef[] = [];

const plainRefs = (refs: readonly ComposerDocRef[]): DocRef[] =>
  refs.map(({ documentId, title, version, quote }) => ({ documentId, title, version, quote }));

/**
 * The session's document pills and what the composer does with them: append
 * them on send, keep them back for commands, bring them back from a
 * rolled-back or recalled message.
 */
export function useComposerDocRefs(
  sessionId: string,
  input: { text: string; mode: "prompt" | "shell"; commands: readonly SlashCommand[] },
) {
  const refs = useAppStore((s) => s.composerDocRefs[sessionId] ?? NONE);
  const holdNow = refs.length > 0 && holdsDocRefsBack(input.text, input.mode, input.commands);
  // The pills as they were when a command was sent past them. The note stays
  // while they are unchanged (any add, remove or session switch is a new
  // array).
  const [heldPills, setHeldPills] = useState<readonly ComposerDocRef[] | null>(null);
  const inputRef = useRef(input);
  useEffect(() => {
    inputRef.current = input;
  });
  // Prompt history (Shift+Up/Down): a recalled message shows its own pills;
  // the draft's pills come back when the user returns to the draft.
  const historyStash = useRef<DocRef[] | null>(null);
  useEffect(() => {
    historyStash.current = null;
  }, [sessionId]);

  /** The message to send. A prompt gets one block per pill and the pills are
   *  cleared; a command (or shell command) is sent as typed and the pills
   *  stay for the next message. */
  const consume = useCallback(
    (text: string) => {
      const { mode, commands } = inputRef.current;
      const store = useAppStore.getState();
      if (holdsDocRefsBack(text, mode, commands)) {
        const waiting = store.composerDocRefs[sessionId];
        if (waiting && waiting.length > 0) setHeldPills(waiting);
        return text;
      }
      setHeldPills(null);
      historyStash.current = null;
      return composeMessageWithDocRefs(text, store.takeComposerDocRefs(sessionId));
    },
    [sessionId],
  );

  /** A sent message coming back into the composer (rollback): its blocks are
   *  merged into the session's pills (no duplicates, up to the cap) and only
   *  the typed text is returned. */
  const restore = useCallback(
    (content: string) => {
      const parsed = parseMessageDocRefs(content);
      if (parsed.refs.length === 0) return content;
      useAppStore.getState().mergeComposerDocRefs(sessionId, parsed.refs);
      return parsed.text;
    },
    [sessionId],
  );

  const recall = useCallback(
    (content: string) => {
      const store = useAppStore.getState();
      if (historyStash.current === null) {
        historyStash.current = plainRefs(store.composerDocRefs[sessionId] ?? []);
      }
      const parsed = parseMessageDocRefs(content);
      store.setComposerDocRefs(sessionId, parsed.refs);
      return parsed.text;
    },
    [sessionId],
  );
  const returnToDraft = useCallback(
    (draft: string) => {
      if (historyStash.current !== null) {
        useAppStore.getState().setComposerDocRefs(sessionId, historyStash.current);
        historyStash.current = null;
      }
      return draft;
    },
    [sessionId],
  );
  return {
    count: refs.length,
    consume,
    restore,
    recall,
    returnToDraft,
    heldBack: holdNow || (refs.length > 0 && heldPills === refs),
  };
}

/** The pills above the composer's text box, each with a remove button. */
export function ComposerDocRefStrip({
  sessionId,
  heldBack = false,
}: {
  sessionId: string;
  /** Show that the pills are not sent with a command. */
  heldBack?: boolean;
}) {
  const { t } = useTranslation("documents");
  const refs = useAppStore((s) => s.composerDocRefs[sessionId] ?? NONE);
  const remove = useAppStore((s) => s.removeComposerDocRef);
  const openDocumentPane = useAppStore((s) => s.openDocumentPane);
  if (refs.length === 0) return null;
  return (
    <div className={styles.composerStrip}>
      <DocRefPillList
        refs={refs}
        onRemove={(i) => {
          const ref = refs[i];
          if (ref) remove(sessionId, ref.key);
        }}
        onOpen={(ref) => openDocumentPane(ref.documentId, ref.quote === null ? null : ref.version)}
      />
      {heldBack && (
        <p className={styles.heldNote} role="status" data-testid="doc-ref-held-note">
          {t("ask.held_for_command")}
        </p>
      )}
    </div>
  );
}
