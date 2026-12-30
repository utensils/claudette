import { useState } from "react";
import { useTranslation } from "react-i18next";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { relayCreateTeam, relayInvite, relayShareDevice } from "../../services/tauri";
import type { RelayGrantScope, RelayInviteView, RelayRole, RelayStatus } from "../../types/relay";
import { Modal } from "../modals/Modal";
import { Button, SegmentedControl } from "../ui";
import { relayErrorText, toRelayUiError } from "../relay/relayModel";
import { ScopeRolePicker } from "./ScopeRolePicker";
import { scopeIsValid } from "./peopleModel";
import styles from "./People.module.css";

const NEW_TEAM = "";

/**
 * Invite someone to a team, with the role and scope proposed for this
 * machine (confirmed once they join). Pick a teammate already known, or
 * create a link. A link holds a secret: it is kept in this dialog's state
 * only, shown once, copied only by the Copy button, and dropped on close.
 */
export function InviteDialog({
  status,
  onClose,
  initialAccountId = null,
}: {
  status: RelayStatus;
  onClose: () => void;
  initialAccountId?: string | null;
}) {
  const { t } = useTranslation("sidebar");
  const { t: tSettings } = useTranslation("settings");
  const teams = status.teams.teams;
  const [teamId, setTeamId] = useState(teams[0]?.team_id ?? NEW_TEAM);
  const [teamName, setTeamName] = useState("");
  const [target, setTarget] = useState<string | null>(initialAccountId);
  const [how, setHow] = useState<"link" | "person">(initialAccountId ? "person" : "link");
  const [scope, setScope] = useState<RelayGrantScope>({ kind: "targets", targets: [] });
  const [role, setRole] = useState<RelayRole>("viewer");
  const [share, setShare] = useState(true);
  const [created, setCreated] = useState<RelayInviteView | null>(null);
  const [copied, setCopied] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirmClose, setConfirmClose] = useState(false);

  const close = () => {
    setCreated(null);
    onClose();
  };
  // A created link is shown only once: closing (Escape, the backdrop, the
  // close button) before copying it asks first; Done always closes.
  const requestClose = () => {
    if (created?.url && !copied) setConfirmClose(true);
    else close();
  };

  // People already met through a team, other than this account.
  const people = status.teams.contacts.filter((c) => c.status.state === "pinned");
  const ready =
    scopeIsValid(scope) &&
    (teamId !== NEW_TEAM || teamName.trim().length > 0) &&
    (how === "link" || target !== null);

  const create = async () => {
    setBusy(true);
    setError(null);
    try {
      let team = teamId;
      if (team === NEW_TEAM) {
        team = await relayCreateTeam(teamName.trim());
        // A retry after a later step failed reuses this team, never makes
        // a second one.
        setTeamId(team);
      }
      const selfShared = teams
        .find((x) => x.team_id === team)
        ?.devices.some((d) => d.is_self);
      if (share && !selfShared) await relayShareDevice(team, true);
      setCreated(await relayInvite(team, how === "person" ? target : null, role, scope));
    } catch (e) {
      setError(relayErrorText(tSettings, toRelayUiError(e)));
    } finally {
      setBusy(false);
    }
  };

  const copy = async (url: string) => {
    try {
      await writeText(url);
      setCopied(true);
    } catch (e) {
      setError(String(e));
    }
  };

  if (created) {
    return (
      <Modal title={t("people_invite_title")} onClose={requestClose}>
        <div className={styles.stack} data-testid="people-invite-created">
          {created.url ? (
            <>
              <div className={styles.hint}>{t("people_invite_link_once")}</div>
              <input
                className={styles.input}
                value={created.url}
                readOnly
                aria-label={t("people_invite_link_label")}
                data-testid="people-invite-link"
              />
              <div className={styles.inline}>
                <span className={styles.hint}>{t("people_invite_your_fp")}</span>
                <span className={styles.fingerprint}>{status.account?.fingerprint}</span>
              </div>
              <div className={styles.actions}>
                {copied && <span className={styles.hint}>{t("people_invite_copied")}</span>}
                <Button variant="secondary" onClick={() => void copy(created.url ?? "")}>
                  {t("people_invite_copy")}
                </Button>
              </div>
            </>
          ) : (
            <div className={styles.hint}>{t("people_invite_sent")}</div>
          )}
          {error && <div className={styles.error}>{error}</div>}
          {confirmClose && (
            <div className={styles.warning} role="alert" data-testid="people-invite-close-uncopied">
              <div className={styles.hint}>{t("people_invite_close_uncopied")}</div>
              <div className={styles.actions}>
                <Button size="sm" variant="ghost" onClick={() => setConfirmClose(false)}>
                  {t("people_cancel")}
                </Button>
                <Button size="sm" variant="secondary" onClick={close}>
                  {t("people_invite_close_anyway")}
                </Button>
              </div>
            </div>
          )}
          <div className={styles.actions}>
            <Button variant="ghost" onClick={close}>
              {t("people_done")}
            </Button>
          </div>
        </div>
      </Modal>
    );
  }

  return (
    <Modal title={t("people_invite_title")} onClose={close}>
      <div className={styles.stack}>
        <label className={styles.fieldLabel} htmlFor="people-team">
          {t("people_team")}
        </label>
        <select
          id="people-team"
          className={styles.select}
          autoFocus
          value={teamId}
          onChange={(e) => setTeamId(e.target.value)}
        >
          {teams.map((x) => (
            <option key={x.team_id} value={x.team_id}>
              {x.name}
            </option>
          ))}
          <option value={NEW_TEAM}>{t("people_team_new")}</option>
        </select>
        {teamId === NEW_TEAM && (
          <input
            className={styles.input}
            value={teamName}
            maxLength={64}
            onChange={(e) => setTeamName(e.target.value)}
            aria-label={t("people_team_name")}
            placeholder={t("people_team_name")}
          />
        )}
        <SegmentedControl<"link" | "person">
          aria-label={t("people_invite_how")}
          size="sm"
          value={how}
          onChange={setHow}
          options={[
            { value: "link", label: t("people_invite_by_link") },
            { value: "person", label: t("people_invite_by_person"), disabled: people.length === 0 },
          ]}
        />
        {how === "person" && (
          <select
            className={styles.select}
            value={target ?? ""}
            onChange={(e) => setTarget(e.target.value || null)}
            aria-label={t("people_invite_person")}
          >
            <option value="">{t("people_invite_pick")}</option>
            {people.map((p) => (
              <option key={p.account_id} value={p.account_id}>
                {p.display_name} ({p.fingerprint})
              </option>
            ))}
          </select>
        )}
        <ScopeRolePicker
          scope={scope}
          role={role}
          onChange={(s, r) => {
            setScope(s);
            setRole(r);
          }}
        />
        <label className={styles.targetRow}>
          <input type="checkbox" checked={share} onChange={(e) => setShare(e.target.checked)} />
          {t("people_invite_share_device")}
        </label>
        <div className={styles.hint}>{t("people_invite_confirm_later")}</div>
        {error && <div className={styles.error}>{error}</div>}
        <div className={styles.actions}>
          <Button variant="ghost" onClick={close}>
            {t("people_cancel")}
          </Button>
          <Button variant="primary" disabled={busy || !ready} onClick={() => void create()}>
            {how === "link" ? t("people_invite_create_link") : t("people_invite_send")}
          </Button>
        </div>
      </div>
    </Modal>
  );
}
