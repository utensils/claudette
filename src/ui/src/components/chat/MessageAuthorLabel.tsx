import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import type { MessageAuthor } from "../../types/chat";
import {
  type AuthorContext,
  type AuthorDisplay,
  describeAuthor,
  shortFingerprint,
} from "../../utils/authorDisplay";
import styles from "./MessageAuthor.module.css";

/** The author context of a workspace: whether it is remote, this device's
 *  relay id, and whether the remote host records authors. */
export function useAuthorContext(workspaceId: string | null | undefined): AuthorContext {
  const connectionId = useAppStore((s) =>
    workspaceId
      ? (s.workspaces.find((w) => w.id === workspaceId)?.remote_connection_id ?? null)
      : null,
  );
  const hostAttributes = useAppStore((s) =>
    connectionId ? !!s.attributingConnections[connectionId] : false,
  );
  const ownRelayDeviceId = useAppStore((s) => s.relayStatus?.device_id ?? null);
  return { remote: connectionId != null, ownRelayDeviceId, hostAttributes };
}

/** An author's name. Names come from other devices, so each is isolated
 *  (`<bdi>`) and can never reorder the text around it. A device carries a
 *  "device" qualifier so its name cannot pass for "You" or "Host"; a name
 *  the relay supplied carries "unverified" and the fingerprint. The full
 *  detail is in the text itself (visually hidden), not only a tooltip. */
export function AuthorName({ display }: { display: AuthorDisplay }) {
  const { t } = useTranslation("chat");
  switch (display.kind) {
    case "you":
      return <>{t("you_label")}</>;
    case "host":
      return <span className={styles.name}>{t("author_host")}</span>;
    case "other":
      return <span className={styles.name}>{t("author_other")}</span>;
    case "device":
      return (
        <span className={styles.author}>
          <bdi className={styles.name}>{display.name}</bdi>{" "}
          <span className={styles.qualifier}>{t("author_device")}</span>
        </span>
      );
    case "person": {
      const name = display.name ?? t("author_unnamed");
      const detail = t("author_person_title", {
        name,
        fingerprint: display.fingerprint,
        device: display.device,
      });
      return (
        <span className={styles.author} title={detail}>
          <span aria-hidden="true">
            <bdi className={styles.name}>{name}</bdi>{" "}
            {display.name && <span className={styles.qualifier}>{t("author_unverified")}</span>}{" "}
            <span className={styles.fingerprint}>{shortFingerprint(display.fingerprint)}</span>
          </span>
          <span className={styles.visuallyHidden}>{detail}</span>
        </span>
      );
    }
  }
}

/** The role label of a user message: who sent it. */
export function MessageAuthorLabel({
  author,
  workspaceId,
  messageId,
}: {
  author: MessageAuthor | null | undefined;
  workspaceId: string;
  messageId: string;
}) {
  const ctx = useAuthorContext(workspaceId);
  const sentHere = useAppStore((s) => !!s.sentHereMessageIds[messageId]);
  return <AuthorName display={describeAuthor(author, ctx, sentHere)} />;
}
