import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useRelayPeople } from "../../hooks/useRelayPeople";
import { useAppStore } from "../../stores/useAppStore";
import { Button } from "../ui";
import { ConnectedPeople } from "./ConnectedPeople";
import { IncomingInvites } from "./IncomingInvites";
import { InviteDialog } from "./InviteDialog";
import { JoinLinkDialog } from "./JoinLinkDialog";
import { KeyChangeWarning } from "./KeyChangeWarning";
import { TeammateRow } from "./TeammateRow";
import { identityChanges, onlineCount, showPeople, teamGroups } from "./peopleModel";
import styles from "./People.module.css";

/**
 * "People" in the sidebar (issue 1128): teammates by team with presence, their
 * fingerprints and how each was verified, incoming invites, a blocking
 * warning for every changed identity, the invite and join-by-link flows,
 * and this machine's connected people. Renders nothing unless this device
 * is enrolled on a relay that offers teams; it reads the relay status the
 * sidebar already follows, so mounting it at launch starts nothing.
 */
export function PeopleSection() {
  const status = useAppStore((s) => s.relayStatus);
  if (!showPeople(status)) return null;
  return <PeopleBody />;
}

function PeopleBody() {
  const { t } = useTranslation("sidebar");
  const status = useAppStore((s) => s.relayStatus);
  const { people, refresh } = useRelayPeople();
  const [dialog, setDialog] = useState<"invite" | "join" | null>(null);
  // The user's toggle, and how many waiting requests they last hid: a new
  // request opens the host's people again on its own.
  const [showHost, setShowHost] = useState(false);
  const [hiddenWaiting, setHiddenWaiting] = useState(0);
  if (!status) return null;
  const groups = teamGroups(status);
  const changes = identityChanges(status);
  const connected = people?.connected.filter((s) => !s.own_account).length ?? 0;
  const waiting = people?.join_requests.length ?? 0;
  // Requests answered meanwhile lower the mark, so the next one reopens.
  if (hiddenWaiting > waiting) setHiddenWaiting(waiting);
  const expanded = showHost || waiting > hiddenWaiting;
  const toggleHost = () => {
    if (expanded) {
      setShowHost(false);
      setHiddenWaiting(waiting);
    } else {
      setShowHost(true);
    }
  };

  return (
    <div className={styles.section} data-testid="people-section">
      <div className={styles.header}>
        <span className={styles.label}>
          {t("people_section", { count: onlineCount(groups) })}
        </span>
        <span className={styles.headerActions}>
          <Button size="sm" variant="ghost" onClick={() => setDialog("join")}>
            {t("people_join_link")}
          </Button>
          <Button size="sm" variant="ghost" onClick={() => setDialog("invite")}>
            {t("people_invite")}
          </Button>
        </span>
      </div>
      {changes.map((c) => (
        <KeyChangeWarning key={c.account_id} contact={c} />
      ))}
      <IncomingInvites status={status} />
      {status.teams.error && <div className={`${styles.error} ${styles.group}`}>{status.teams.error}</div>}
      {groups.length === 0 && <div className={`${styles.hint} ${styles.group}`}>{t("people_no_teams")}</div>}
      {groups.map((g) => (
        <div key={g.team.team_id} className={styles.group}>
          <div className={styles.teamName}>{g.team.name}</div>
          {g.teammates.length === 0 && <div className={styles.hint}>{t("people_team_empty")}</div>}
          {g.teammates.map((m) => (
            <TeammateRow key={m.accountId} mate={m} />
          ))}
        </div>
      ))}
      <div className={styles.group}>
        <div className={styles.row}>
          <span className={styles.teamName}>
            {t("people_connected", { count: connected })}
            {waiting > 0 ? ` · ${t("people_waiting", { count: waiting })}` : ""}
          </span>
          <Button size="sm" variant="ghost" aria-expanded={expanded} onClick={toggleHost}>
            {expanded ? t("people_hide") : t("people_manage")}
          </Button>
        </div>
        {expanded && (
          <ConnectedPeople status={status} people={people} refresh={refresh} />
        )}
      </div>
      {dialog === "invite" && <InviteDialog status={status} onClose={() => setDialog(null)} />}
      {dialog === "join" && <JoinLinkDialog onClose={() => setDialog(null)} />}
    </div>
  );
}
