import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { claudeLoginKey } from "../../stores/slices/claudeAccountsSlice";
import { useAppStore } from "../../stores/useAppStore";
import { accessBadgeGroups } from "../chat/modelAccess";
import { Button, Icon, LoadingLabel } from "../ui";
import styles from "../settings/Settings.module.css";

/** Which access programs Anthropic reports for a signed-in Claude login, such
 *  as the Cyber Verification Program, and the models they cover. */
export function ClaudeModelAccessStatus({ accountId }: { accountId: string | null }) {
  const { t, i18n } = useTranslation("settings");
  const access = useAppStore((s) => s.claudeModelAccess[claudeLoginKey(accountId)]);
  const load = useAppStore((s) => s.loadClaudeModelAccess);
  const [loading, setLoading] = useState(true);

  const refresh = useCallback(
    async (mode: "if_stale" | "force") => {
      setLoading(true);
      await load(accountId, mode);
      setLoading(false);
    },
    [accountId, load],
  );

  useEffect(() => {
    void refresh("if_stale");
  }, [refresh]);

  const groups = access ? accessBadgeGroups(access) : [];
  const checkedAt = access?.checked_at_ms ?? null;

  return (
    <div className={styles.authInlineStatus}>
      <div className={styles.inlineControl}>
        <span>{t("claude_access_label")}</span>
        <Button
          size="sm"
          variant="ghost"
          icon={<Icon name="refresh" size={14} />}
          disabled={loading}
          onClick={() => void refresh("force")}
        >
          {t("claude_access_refresh")}
        </Button>
      </div>
      {loading && !access ? (
        <LoadingLabel />
      ) : checkedAt === null ? (
        <div>{t("claude_access_unknown")}</div>
      ) : groups.length === 0 ? (
        <div>{t("claude_access_none")}</div>
      ) : (
        groups.map(({ badge, models }) => (
          <div key={badge}>{t("claude_access_group", { badge, models: models.join(", ") })}</div>
        ))
      )}
      {access?.error && <div>{access.error}</div>}
      {checkedAt !== null && (
        <div>
          {t("claude_access_checked", {
            time: new Date(checkedAt).toLocaleString(i18n.language),
          })}
        </div>
      )}
    </div>
  );
}
