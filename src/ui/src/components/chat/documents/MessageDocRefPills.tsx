import { useMemo } from "react";
import { useAppStore } from "../../../stores/useAppStore";
import type { ChatMessage } from "../../../types/chat";
import { parseMessageRefs, type MessageRef } from "./composerRefs";
import { DocRefPillList } from "./DocRefPill";
import styles from "./DocRefPill.module.css";

const NONE: MessageRef[] = [];

/**
 * A transcript message split into its typed text and document references.
 * Only user messages are parsed: an assistant or system message that
 * contains block-shaped text shows it as text, never as a pill.
 */
export function useUserMessageDocRefs(
  role: ChatMessage["role"],
  content: string,
): { userText: string; docRefs: MessageRef[] } {
  return useMemo(() => {
    if (role !== "User") return { userText: content, docRefs: NONE };
    const parsed = parseMessageRefs(content);
    return { userText: parsed.text, docRefs: parsed.refs };
  }, [role, content]);
}

/** The pills of a sent message; clicking one opens the document. */
export function MessageDocRefPills({ refs }: { refs: readonly MessageRef[] }) {
  const openDocumentPane = useAppStore((s) => s.openDocumentPane);
  return (
    <DocRefPillList
      refs={refs}
      className={styles.messageList}
      onOpen={(ref) => {
        if (ref.documentId !== null) openDocumentPane(ref.documentId, ref.quote === null ? null : ref.version);
      }}
    />
  );
}
