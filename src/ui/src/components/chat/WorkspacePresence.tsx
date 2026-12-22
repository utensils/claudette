import { useTranslation } from "react-i18next";
import { usePresenceEvents, useReportPresence } from "../../hooks/useWorkspacePresence";
import { useAppStore } from "../../stores/useAppStore";
import type { PresenceParticipant } from "../../types/presence";
import { describeAuthor, othersPresent } from "../../utils/authorDisplay";
import { AuthorName, useAuthorContext } from "./MessageAuthorLabel";
import { WorkspaceConnectedPeople } from "../people/WorkspaceConnectedPeople";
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
  // Report only when someone else could see it: on another machine's
  // workspace, or while this machine is shared or on a relay.
  const sharing = useAppStore((s) => s.localServerRunning || !!s.relayStatus?.enabled);
  usePresenceEvents();
  useReportPresence(
    workspaceId,
    remoteConnectionId,
    chatSessionId,
    remoteConnectionId != null || sharing,
  );
  const ctx = useAuthorContext(workspaceId);
  const participants = useAppStore((s) => s.workspacePresence[workspaceId] ?? NO_PARTICIPANTS);
  const selfKey = useAppStore((s) =>
    remoteConnectionId ? (s.presenceSelfKeys[remoteConnectionId] ?? null) : null,
  );
  const others = othersPresent(participants, { ...ctx, selfKey });
  // The host's "Connected people" control shows even when nobody is here
  // right now; it renders nothing unless someone can see this workspace.
  if (others.length === 0) return <WorkspaceConnectedPeople workspaceId={workspaceId} standalone />;

  return (
    // Not a live region: presence changes every few seconds and would
    // interrupt a screen reader. Each chip carries its full detail.
    <div
      className={styles.presenceBar}
      role="group"
      aria-label={t("presence_label")}
      data-testid="workspace-presence"
    >
      <span className={styles.presenceLabel} aria-hidden="true">
        {t("presence_here")}
      </span>
      {others.map((p) => (
        <span key={p.key} className={styles.presenceChip} data-testid="presence-participant">
          <AuthorName display={describeAuthor(p.author, ctx)} />
          <span className={styles.presenceActivity}>{t(activityKey(p))}</span>
        </span>
      ))}
      <WorkspaceConnectedPeople workspaceId={workspaceId} />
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
