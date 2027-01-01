import { useTranslation } from "react-i18next";
import { Button } from "../../../ui";
import { relayConfirmTeams, relayLeaveTeam } from "../../../../services/tauri";
import type { RelayTeamsSnapshot, RelayUnconfirmedTeam } from "../../../../types/relay";
import { SettingGroup, SettingRow } from "../../SettingRow";
import styles from "./RelaySettings.module.css";

type Run = (name: string, action: () => Promise<unknown>) => Promise<boolean>;

/**
 * Teams the relay lists that this device does not recognise (D105). This is
 * the only place that names them. The first ones of a new device can be
 * confirmed together; the ids sent are the ones shown.
 */
export function RelayUnconfirmedTeams({
  teams,
  run,
  busy,
}: {
  teams: RelayTeamsSnapshot;
  run: Run;
  busy: string | null;
}) {
  const { t } = useTranslation("settings");
  const { unconfirmed } = teams;
  if (unconfirmed.length === 0) return null;
  const confirm = (ids: string[]) => void run("confirm-teams", () => relayConfirmTeams(ids));
  const leave = (id: string) => void run("leave-team", () => relayLeaveTeam(id));
  // Leave asks nothing more, so the row says what it does to an own team.
  const about = (team: RelayUnconfirmedTeam) => {
    if (team.owned) {
      return t(team.only_member ? "relay_unconfirmed_own_alone" : "relay_unconfirmed_own");
    }
    return team.owner_name
      ? t("relay_unconfirmed_owner", { owner: team.owner_name })
      : t("relay_unconfirmed_no_owner");
  };
  return (
    <div data-testid="relay-unconfirmed-teams">
      <SettingGroup title={t("relay_unconfirmed_group")}>
        <SettingRow label={t("relay_unconfirmed_title")} description={t("relay_unconfirmed_desc")} />
        {unconfirmed.map((team) => (
          <SettingRow
            key={team.team_id}
            label={team.name}
            description={about(team)}
          >
            <span className={styles.inline}>
              <Button
                size="sm"
                variant="ghost"
                disabled={busy !== null}
                aria-label={t("relay_unconfirmed_leave_aria", { name: team.name })}
                onClick={() => leave(team.team_id)}
              >
                {t("relay_unconfirmed_leave")}
              </Button>
              <Button
                size="sm"
                disabled={busy !== null}
                aria-label={t("relay_unconfirmed_confirm_aria", { name: team.name })}
                onClick={() => confirm([team.team_id])}
              >
                {t("relay_unconfirmed_confirm")}
              </Button>
            </span>
          </SettingRow>
        ))}
        {teams.first_teams && unconfirmed.length > 1 && (
          <SettingRow
            label={t("relay_unconfirmed_all_title")}
            description={t("relay_unconfirmed_all_desc", {
              names: unconfirmed.map((team) => team.name).join(", "),
            })}
          >
            <Button
              size="sm"
              disabled={busy !== null}
              onClick={() => confirm(unconfirmed.map((team) => team.team_id))}
            >
              {t("relay_unconfirmed_confirm_all")}
            </Button>
          </SettingRow>
        )}
      </SettingGroup>
    </div>
  );
}
