import { useMemo } from "react";
import { useAppStore } from "../../../stores/useAppStore";
import type { ChatMessage } from "../../../types/chat";
import { parseMessageDocRefs, type DocRef } from "./docRefBlock";
import { DocRefPillList } from "./DocRefPill";
import styles from "./DocRefPill.module.css";

const NONE: DocRef[] = [];

/**
 * A transcript message split into its typed text and document references.
 * Only user messages are parsed: an assistant or system message that
 * contains block-shaped text shows it as text, never as a pill.
 */
export function useUserMessageDocRefs(
  role: ChatMessage["role"],
  content: string,
): { userText: string; docRefs: DocRef[] } {
  return useMemo(() => {
    if (role !== "User") return { userText: content, docRefs: NONE };
    const parsed = parseMessageDocRefs(content);
    return { userText: parsed.text, docRefs: parsed.refs };
  }, [role, content]);
}

/** The pills of a sent message; clicking one opens the document. */
export function MessageDocRefPills({ refs }: { refs: readonly DocRef[] }) {
  const openDocumentPane = useAppStore((s) => s.openDocumentPane);
  return (
    <DocRefPillList
      refs={refs}
      className={styles.messageList}
      onOpen={(ref) => openDocumentPane(ref.documentId, ref.quote === null ? null : ref.version)}
    />
  );
}
