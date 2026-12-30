import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { BotSource, ListedBot } from "../../../types/bots";
import { Button } from "../../ui";
import { BotPictureView } from "./BotPictureView";
import { canChange, hasBot } from "./botModel";
import { botIssueText } from "./botText";
import styles from "./Bots.module.css";

interface BotRowProps {
  listed: ListedBot;
  onEdit: () => void;
  onDuplicate: () => void;
  /** Open the details, with the approval for a usable repository bot. */
  onDetails: () => void;
  onDelete: () => void;
  onRevoke: () => void;
  onExport?: () => void;
}

const SHADOW_KEY = {
  app: "bots_shadowed_by_app",
  builtin: "bots_shadowed_by_builtin",
  repository: "bots_shadowed_by_repository",
} as const satisfies Record<BotSource, string>;

export function BotRow({
  listed,
  onEdit,
  onDuplicate,
  onDetails,
  onDelete,
  onRevoke,
  onExport,
}: BotRowProps) {
  const { t } = useTranslation("settings");
  const [confirming, setConfirming] = useState(false);
  const keep = useRef<HTMLButtonElement>(null);
  const remove = useRef<HTMLButtonElement>(null);
  const wasConfirming = useRef(false);
  // The clicked button is replaced, so focus has to follow by hand.
  useEffect(() => {
    if (confirming) keep.current?.focus();
    else if (wasConfirming.current) remove.current?.focus();
    wasConfirming.current = confirming;
  }, [confirming]);

  const { bot, source, approval } = listed;
  const name = bot?.name || listed.handle || t("bots_unnamed");
  const changeable = canChange(listed);
  const waiting = approval === "needed" || approval === "outdated";
  // A bot another one stands in for cannot run, so there is nothing to approve yet.
  const approvable = listed.fingerprint !== null && listed.shadowed_by === null;

  return (
    <li className={styles.row} data-bot={`${source}:${listed.handle}`} aria-label={name}>
      <BotPictureView picture={bot?.picture ?? null} />
      <div className={styles.rowMain}>
        <div className={styles.rowTitle}>
          <span className={styles.rowName}>{name}</span>
          {listed.handle && <span className={styles.mono}>{listed.handle}</span>}
        </div>
        {bot?.purpose && <p className={styles.rowText}>{bot.purpose}</p>}
        <div className={styles.badges}>
          {listed.issues.length > 0 && <span className={styles.badgeError}>{t("bots_unusable")}</span>}
          {approvable && approval === "needed" && (
            <span className={styles.badgeWarning}>{t("bots_approval_needed")}</span>
          )}
          {approvable && approval === "outdated" && (
            <span className={styles.badgeWarning}>{t("bots_approval_outdated")}</span>
          )}
          {approval === "approved" && <span className={styles.badge}>{t("bots_approval_approved")}</span>}
          {listed.access && <span className={styles.badge}>{t(`bots_access_${listed.access}`)}</span>}
          {bot && waiting && (
            <span className={styles.badge}>
              {t("bots_access_asks", { level: t(`bots_access_${bot.permission}`) })}
            </span>
          )}
        </div>
        {listed.shadowed_by && <p className={styles.rowText}>{t(SHADOW_KEY[listed.shadowed_by])}</p>}
        {listed.unavailable && !listed.shadowed_by && (
          <p className={styles.rowText}>{t(`bots_unavailable_${listed.unavailable}`)}</p>
        )}
        {listed.issues.map((issue, i) => (
          <p key={i} className={styles.fieldError}>
            {botIssueText(issue, t)}
          </p>
        ))}
      </div>
      <div className={styles.rowActions}>
        {confirming ? (
          <>
            <Button
              size="sm"
              variant="destructive"
              data-field="delete.confirm"
              aria-label={t("bots_action_for", { action: t("bots_delete_confirm"), name })}
              onClick={onDelete}
            >
              {t("bots_delete_confirm")}
            </Button>
            <Button ref={keep} size="sm" data-field="delete.keep" onClick={() => setConfirming(false)}>
              {t("bots_delete_keep")}
            </Button>
          </>
        ) : (
          <>
            {source !== "app" && bot && (
              <Button
                size="sm"
                data-field="details"
                aria-label={t("bots_action_for", {
                  action: approvable ? t("bots_review") : t("bots_view"),
                  name,
                })}
                onClick={onDetails}
              >
                {approvable ? t("bots_review") : t("bots_view")}
              </Button>
            )}
            {(approval === "approved" || listed.unavailable === "approval_left") && (
              <Button
                size="sm"
                data-field="revoke"
                aria-label={t("bots_action_for", { action: t("bots_revoke"), name })}
                onClick={onRevoke}
              >
                {t("bots_revoke")}
              </Button>
            )}
            {changeable && bot && (
              <Button
                size="sm"
                data-field="edit"
                aria-label={t("bots_action_for", { action: t("bots_edit"), name })}
                onClick={onEdit}
              >
                {t("bots_edit")}
              </Button>
            )}
            {hasBot(listed) && (
              <Button
                size="sm"
                data-field="duplicate"
                aria-label={t("bots_action_for", { action: t("bots_duplicate"), name })}
                onClick={onDuplicate}
              >
                {t("bots_duplicate")}
              </Button>
            )}
            {hasBot(listed) && onExport && (
              <Button
                size="sm"
                data-field="export"
                aria-label={t("bots_action_for", { action: t("bundle_export", "Export"), name })}
                onClick={onExport}
              >
                {t("bundle_export", "Export")}
              </Button>
            )}
            {changeable && (
              <Button
                ref={remove}
                size="sm"
                variant="destructive"
                data-field="delete"
                aria-label={t("bots_action_for", { action: t("bots_delete"), name })}
                onClick={() => setConfirming(true)}
              >
                {t("bots_delete")}
              </Button>
            )}
          </>
        )}
      </div>
    </li>
  );
}
