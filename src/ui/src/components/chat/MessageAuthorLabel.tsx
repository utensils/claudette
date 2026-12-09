import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import type { MessageAuthor } from "../../types/chat";
import { type AuthorDisplay, describeAuthor, shortFingerprint } from "../../utils/authorDisplay";
import styles from "./MessageAuthor.module.css";

/** The author context of a workspace: whether it is remote, and this
 *  device's relay id. */
export function useAuthorContext(workspaceId: string | null | undefined) {
  const remote = useAppStore(
    (s) =>
      !!workspaceId &&
      s.workspaces.some((w) => w.id === workspaceId && w.remote_connection_id != null),
  );
  const ownRelayDeviceId = useAppStore((s) => s.relayStatus?.device_id ?? null);
  return { remote, ownRelayDeviceId };
}

/** An author's name, with "unverified" and the fingerprint for a name the
 *  relay supplied. */
export function AuthorName({ display }: { display: AuthorDisplay }) {
  const { t } = useTranslation("chat");
  switch (display.kind) {
    case "you":
      return <>{t("you_label")}</>;
    case "host":
      return <span className={styles.name}>{t("author_host")}</span>;
    case "device":
      return <span className={styles.name}>{display.name}</span>;
    case "person": {
      const fingerprint = shortFingerprint(display.fingerprint);
      return (
        <span
          title={t("author_person_title", {
            name: display.name ?? t("author_unnamed"),
            fingerprint: display.fingerprint,
            device: display.device,
          })}
        >
          <span className={styles.name}>{display.name ?? t("author_unnamed")}</span>{" "}
          {display.name && <span className={styles.unverified}>{t("author_unverified")}</span>}{" "}
          <span className={styles.fingerprint}>{fingerprint}</span>
        </span>
      );
    }
  }
}

/** The role label of a user message: who sent it. */
export function MessageAuthorLabel({
  author,
  workspaceId,
}: {
  author: MessageAuthor | null | undefined;
  workspaceId: string;
}) {
  const ctx = useAuthorContext(workspaceId);
  return <AuthorName display={describeAuthor(author, ctx)} />;
}
