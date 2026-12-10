import { useState } from "react";
import { useTranslation } from "react-i18next";
import {
  relayAnswerJoinRequest,
  relayConfirmInviteGrant,
  relayDismissProposal,
  relayEndSession,
  relayRemovePerson,
  relaySetAskBeforeJoin,
  relaySetPersonRole,
} from "../../services/tauri";
import type {
  RelayContact,
  RelayGrantScope,
  RelayInviteProposal,
  RelayPeople,
  RelayPersonGrant,
  RelayRole,
  RelayStatus,
  RelayUiError,
} from "../../types/relay";
import { Button, Switch } from "../ui";
import { ConfirmButton } from "../settings/sections/relay/ConfirmButton";
import { relayErrorText, toRelayUiError } from "../relay/relayModel";
import {
  connectedToWorkspace,
  personName,
  proposalsFor,
  rolesForScope,
  transportKey,
} from "./peopleModel";
import styles from "./People.module.css";

export interface WorkspaceFilter {
  workspaceId: string;
  repositoryId: string | null;
}

function grantCovers(grant: RelayPersonGrant, filter: WorkspaceFilter): boolean {
  if (grant.scope.kind === "whole_machine") return true;
  return grant.scope.targets.some(
    (t) =>
      (t.kind === "workspace" && t.id === filter.workspaceId) ||
      (t.kind === "repository" && t.id === filter.repositoryId),
  );
}

/**
 * The host's people on this machine: who holds a grant, who is connected
 * now, who waits to join, and teammates whose invite proposal awaits
 * confirmation. Role changes apply to the person's whole grant at once;
 * removing a person ends their sessions and stops the agents they
 * started (issue 1173). "Ask me before anyone joins" is machine-wide.
 * `filter` narrows it to the people who can see one workspace.
 */
export function ConnectedPeople({
  status,
  people,
  refresh,
  filter = null,
}: {
  status: RelayStatus | null;
  people: RelayPeople | null;
  refresh: () => void;
  filter?: WorkspaceFilter | null;
}) {
  const { t } = useTranslation("sidebar");
  const { t: tSettings } = useTranslation("settings");
  const [error, setError] = useState<RelayUiError | null>(null);
  if (!people) return null;

  const run = async (f: () => Promise<unknown>) => {
    setError(null);
    try {
      await f();
    } catch (e) {
      setError(toRelayUiError(e));
    } finally {
      refresh();
    }
  };

  const sessions = filter
    ? connectedToWorkspace(people, filter.workspaceId, filter.repositoryId)
    : people.connected.filter((s) => !s.own_account);
  const grants = filter ? people.grants.filter((g) => grantCovers(g, filter)) : people.grants;
  const now = Date.now();
  const toConfirm = filter
    ? []
    : (status?.teams.contacts ?? [])
        .filter((c) => c.status.state === "pinned" && c.fingerprint)
        .map((c) => ({ contact: c, proposals: proposalsFor(c.account_id, status, people, now) }))
        .filter((x) => x.proposals.length > 0);
  const scopeLabel = (scope: RelayGrantScope) =>
    scope.kind === "whole_machine"
      ? t("people_scope_machine")
      : t("people_scope_count", { count: scope.targets.length });
  const transportLabel = (transport: string) => {
    const key = transportKey(transport);
    return key ? t(key) : transport;
  };
  const teamName = (id: string | null) =>
    status?.teams.teams.find((x) => x.team_id === id)?.name ?? "";

  return (
    <div className={styles.stack} data-testid="connected-people">
      <div className={styles.row}>
        <span className={styles.hint}>{t("people_ask_before_join")}</span>
        <Switch
          checked={people.ask_before_join}
          label={t("people_ask_before_join")}
          onChange={(on) => void run(() => relaySetAskBeforeJoin(on))}
        />
      </div>

      {people.join_requests.map((r) => (
        <div key={r.id} className={styles.warning} role="alert" data-testid="people-join-request">
          <div className={styles.hint}>
            {t("people_join_request", { device: r.device_name, role: t(`people_role_${r.role}`) })}
          </div>
          <div className={styles.inline}>
            <span className={styles.hint}>{t("people_fingerprint")}</span>
            <span className={styles.fingerprint}>{r.account_fingerprint}</span>
          </div>
          <div className={styles.hint}>{t("people_name_unverified", { name: r.display_name })}</div>
          <div className={styles.actions}>
            <Button size="sm" variant="ghost" onClick={() => void run(() => relayAnswerJoinRequest(r.id, false))}>
              {t("people_deny")}
            </Button>
            <Button size="sm" variant="secondary" onClick={() => void run(() => relayAnswerJoinRequest(r.id, true))}>
              {t("people_approve")}
            </Button>
          </div>
        </div>
      ))}

      {toConfirm.map(({ contact, proposals }) => (
        <ConfirmGrantCard
          key={contact.account_id}
          contact={contact}
          proposal={proposals[0]}
          team={teamName(proposals[0].team_id)}
          scope={scopeLabel(proposals[0].scope)}
          run={run}
        />
      ))}

      {grants.length === 0 && sessions.length === 0 && (
        <div className={styles.hint}>{t("people_nobody")}</div>
      )}

      {grants.map((g) => {
        const name = personName(g.account_id, status, people) ?? t("people_unnamed");
        const live = sessions.filter((s) => s.guest_account_id === g.account_id);
        return (
          <div key={g.account_id} className={styles.person} data-testid="people-grant">
            <div className={styles.personLine}>
              <span
                className={`${styles.presence} ${live.length > 0 ? styles.presenceOnline : ""}`}
                aria-hidden="true"
              />
              <span className={styles.name}>{name}</span>
              <span className={styles.badge}>{scopeLabel(g.scope)}</span>
            </div>
            <div className={styles.detail}>
              <span className={styles.fingerprint}>{g.account_fingerprint}</span>
              <div className={styles.inline}>
                <select
                  className={styles.select}
                  value={g.role}
                  aria-label={t("people_role_for", { name })}
                  title={t("people_role_whole_grant")}
                  onChange={(e) =>
                    void run(() => relaySetPersonRole(g.account_id, e.target.value as RelayRole))
                  }
                >
                  {rolesForScope(g.scope).map((r) => (
                    <option key={r} value={r}>
                      {t(`people_role_${r}`)}
                    </option>
                  ))}
                </select>
                <ConfirmButton
                  label={t("people_remove")}
                  question={t("people_remove_question", { name })}
                  onConfirm={() => void run(() => relayRemovePerson(g.account_id))}
                />
              </div>
              {g.scope.kind === "targets" && (
                <span className={styles.hint}>{t("people_viewer_cap")}</span>
              )}
              {live.map((s) => (
                <div key={s.session_id} className={styles.device}>
                  <span className={styles.deviceName}>
                    {t("people_session", {
                      device: s.device_name,
                      transport: transportLabel(s.transport),
                    })}
                  </span>
                  <Button size="sm" variant="ghost" onClick={() => void run(() => relayEndSession(s.session_id))}>
                    {t("people_end_session")}
                  </Button>
                </div>
              ))}
            </div>
          </div>
        );
      })}
      {error && <div className={styles.error}>{relayErrorText(tSettings, error)}</div>}
    </div>
  );
}

/**
 * Confirm the access an invite proposed for a teammate who joined (issue
 * 1268). A link names nobody, so the card says only that someone in the
 * team may have used it; the name is the relay's, unverified. The host
 * types the fingerprint the person reads out, and core grants only if it
 * matches and the person is someone the invite could have been for.
 */
function ConfirmGrantCard({
  contact,
  proposal,
  team,
  scope,
  run,
}: {
  contact: RelayContact;
  proposal: RelayInviteProposal;
  team: string;
  scope: string;
  run: (f: () => Promise<unknown>) => Promise<void>;
}) {
  const { t } = useTranslation("sidebar");
  const [typed, setTyped] = useState("");
  const isLink = proposal.target_account_id === null;
  const vars = { name: contact.display_name, team, role: t(`people_role_${proposal.role}`), scope };
  return (
    <div className={styles.card} data-testid="people-confirm-grant">
      <div className={styles.hint}>
        {isLink ? t("people_confirm_grant_link", vars) : t("people_confirm_grant_targeted", vars)}
      </div>
      <div className={styles.hint}>{t("people_name_unverified", { name: contact.display_name })}</div>
      <div className={styles.hint}>{t("people_confirm_grant_compare")}</div>
      <input
        className={styles.input}
        value={typed}
        onChange={(e) => setTyped(e.target.value)}
        aria-label={t("people_confirm_grant_label")}
        placeholder={t("people_compare_placeholder")}
        autoComplete="off"
        spellCheck={false}
        data-testid="people-confirm-fingerprint"
      />
      <div className={styles.actions}>
        <Button
          size="sm"
          variant="ghost"
          onClick={() => void run(() => relayDismissProposal(proposal.invite_id))}
        >
          {t("people_dismiss")}
        </Button>
        <Button
          size="sm"
          variant="secondary"
          disabled={!typed.trim()}
          onClick={() =>
            void run(() =>
              relayConfirmInviteGrant(
                proposal.invite_id,
                contact.account_id,
                typed.trim(),
                contact.display_name,
              ),
            )
          }
        >
          {t("people_confirm_grant_action")}
        </Button>
      </div>
    </div>
  );
}
