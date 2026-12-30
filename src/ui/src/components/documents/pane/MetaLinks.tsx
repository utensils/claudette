import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { openUrl } from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import type { DocumentLink } from "../../../types/documents";
import { openDocumentBesideChat } from "../../chat/documents/docCardActions";
import { useDocumentRecord } from "../../chat/documents/useDocumentRecord";
import { toOpenableUrl } from "../documentFrameMessages";
import { OpenLinkConfirm } from "../OpenLinkConfirm";
import { clipText } from "../status/statusModel";
import styles from "./DocumentMeta.module.css";

/** Where a link to another document goes: the pane beside the chat by
 *  default, the review view when the link is in it. */
export type OpenDocumentLink = (documentId: string) => void;

const openBesideChat: OpenDocumentLink = (id) => openDocumentBesideChat(id, null);

/** Another document, by its title (never its id). Unavailable when it was
 *  deleted or cannot be read: plain text, nothing to open. */
export function DocumentRef({
  id,
  label,
  onOpen = openBesideChat,
}: {
  id: string;
  label?: string;
  onOpen?: OpenDocumentLink;
}) {
  const { t } = useTranslation("documents");
  const lookup = useDocumentRecord(id);
  if (lookup.state === "missing") {
    return <span className={styles.inert}>{label ? clipText(label) : t("lifecycle.document_unavailable")}</span>;
  }
  const title =
    lookup.state === "found" ? clipText(lookup.record.title) : label ? clipText(label) : "…";
  return (
    <button type="button" className={styles.link} onClick={() => onOpen(id)}>
      {title}
    </button>
  );
}

/** One entry of the document's links. */
export function MetaLink({
  link,
  workspaceId,
  onOpenDocument,
}: {
  link: DocumentLink;
  workspaceId: string | null;
  onOpenDocument?: OpenDocumentLink;
}) {
  switch (link.kind) {
    case "document":
      return <DocumentRef id={link.target} label={link.label} onOpen={onOpenDocument} />;
    case "workspace":
      return <WorkspaceLink link={link} workspaceId={workspaceId} />;
    default:
      return <UrlLink link={link} />;
  }
}

/** A file in the workspace the document was written in. Opens only while
 *  that workspace still exists. */
function WorkspaceLink({ link, workspaceId }: { link: DocumentLink; workspaceId: string | null }) {
  const exists = useAppStore((s) => workspaceId !== null && s.workspaces.some((w) => w.id === workspaceId && w.status === "Active"));
  const text = clipText(link.label || link.target);
  if (!exists || workspaceId === null) return <span className={styles.inert}>{text}</span>;
  return (
    <button
      type="button"
      className={styles.link}
      onClick={() => {
        const state = useAppStore.getState();
        state.selectWorkspace(workspaceId);
        state.openFileTab(workspaceId, link.target);
      }}
    >
      {text}
    </button>
  );
}

/** A web page: always behind the same confirmation the document frame uses,
 *  which shows the full address. Anything `toOpenableUrl` refuses is text. */
function UrlLink({ link }: { link: DocumentLink }) {
  const [pending, setPending] = useState<string | null>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const close = () => {
    setPending(null);
    // The dialog took focus and does not give it back.
    buttonRef.current?.focus();
  };
  const url = toOpenableUrl(link.target);
  const text = clipText(link.label || link.target);
  if (url === null) return <span className={styles.inert}>{text}</span>;
  return (
    <>
      <button ref={buttonRef} type="button" className={styles.link} onClick={() => setPending(url)}>
        {text}
      </button>
      {pending !== null && (
        <OpenLinkConfirm
          url={pending}
          onCancel={close}
          onOpen={() => {
            close();
            void openUrl(pending).catch((err) => console.warn("openUrl failed:", err));
          }}
        />
      )}
    </>
  );
}
