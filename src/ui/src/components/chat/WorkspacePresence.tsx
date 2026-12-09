import { useTranslation } from "react-i18next";
import { usePresenceEvents, useReportPresence } from "../../hooks/useWorkspacePresence";
import { useAppStore } from "../../stores/useAppStore";
import type { PresenceParticipant } from "../../types/presence";
import { describeAuthor, othersPresent } from "../../utils/authorDisplay";
import { AuthorName, useAuthorContext } from "./MessageAuthorLabel";
import styles from "./MessageAuthor.module.css";

const NO_PARTICIPANTS: PresenceParticipant[] = [];

/** Who else is in this workspace: viewing, typing or in a
 *  terminal. Also reports this window's own presence while shown. Renders
 *  nothing when nobody else is here. */
export function WorkspacePresence({
  workspaceId,
  chatSessionId,
}: {
  workspaceId: string;
  chatSessionId: string | null;
}) {
  const { t } = useTranslation("chat");
  const remoteConnectionId = useAppStore(
    (s) => s.workspaces.find((w) => w.id === workspaceId)?.remote_connection_id ?? null,
  );
  usePresenceEvents();
  useReportPresence(workspaceId, remoteConnectionId, chatSessionId);
  const ctx = useAuthorContext(workspaceId);
  const participants = useAppStore((s) => s.workspacePresence[workspaceId] ?? NO_PARTICIPANTS);
  const selfKey = useAppStore((s) =>
    remoteConnectionId ? (s.presenceSelfKeys[remoteConnectionId] ?? null) : null,
  );
  const others = othersPresent(participants, { ...ctx, selfKey });
  if (others.length === 0) return null;

  return (
    <div className={styles.presenceBar} role="status" aria-live="polite" data-testid="workspace-presence">
      <span className={styles.presenceLabel}>{t("presence_here")}</span>
      {others.map((p) => (
        <span key={p.key} className={styles.presenceChip} data-testid="presence-participant">
          <AuthorName display={describeAuthor(p.author, ctx)} />
          <span className={styles.presenceActivity}>{t(activityKey(p))}</span>
        </span>
      ))}
    </div>
  );
}

function activityKey(
  p: PresenceParticipant,
): "presence_typing" | "presence_in_terminal" | "presence_viewing" {
  if (p.typing) return "presence_typing";
  if (p.in_terminal) return "presence_in_terminal";
  return "presence_viewing";
}
