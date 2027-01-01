import { useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { completeFactoryOwnerAction, requestFactoryTaskChanges } from "../../services/tauri";
import { factoryErrorMessage } from "../../utils/factoryError";
import type { DeliveryMode } from "../../types/factory";
import styles from "./FactoryView.module.css";
import boardStyles from "./board/Board.module.css";

/** Longest change-request note; core enforces the same limit (D38). */
export const CHANGE_NOTE_MAX_CHARS = 2000;

interface ApprovalControlsProps {
  factoryId: string;
  taskId: string;
  taskTitle: string;
  /** The open owner action whose completion approves the task (D32);
   *  `null` when nothing is open (after a change request). */
  actionId: number | null;
  /** The change request, while it is the round's answer (D38). */
  changesRequested?: string | null;
  /** Another account's Owner made that request, not you (D101). */
  requestedBySomeoneElse?: boolean;
  /** `card`: the compact links on a board card, whose own line already says
   *  what the task waits for. `drawer` (default): the marker and buttons. */
  variant?: "card" | "drawer";
  /** Approving also merges the PR: the card's link says so. */
  mergeAfterApproval?: boolean;
  deliveryMode?: DeliveryMode;
}

/**
 * "Awaiting your approval" with Approve and Request changes, on a card and
 * in the drawer. Approve completes the task's approval action, after which
 * the lead may move the task to done. Request changes asks for a note,
 * closes the open approval ask and wakes the lead (D38); the card then
 * shows the request until the task changes stage, and Approve returns once
 * the lead asks again.
 */
export function ApprovalControls({
  factoryId,
  taskId,
  taskTitle,
  actionId,
  changesRequested,
  requestedBySomeoneElse = false,
  variant = "drawer",
  mergeAfterApproval = false,
  deliveryMode = "per_task_pr",
}: ApprovalControlsProps) {
  const compact = variant === "card";
  const { t } = useTranslation("factory");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [asking, setAsking] = useState(false);
  const [note, setNote] = useState("");

  const run = async (work: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await work();
      await useAppStore.getState().handleFactoryUpdated({ factory_id: factoryId });
      return true;
    } catch (err) {
      setError(factoryErrorMessage(err));
      return false;
    } finally {
      setBusy(false);
    }
  };

  const approve = () => {
    if (actionId !== null) void run(() => completeFactoryOwnerAction(factoryId, actionId, null));
  };

  const send = async (e: FormEvent) => {
    e.preventDefault();
    const text = note.trim();
    if (!text || busy) return;
    if (await run(() => requestFactoryTaskChanges(factoryId, taskId, text))) {
      setAsking(false);
      setNote("");
    }
  };

  return (
    <div
      className={compact ? boardStyles.approvalLinks : styles.approval}
      data-approval-action={actionId}
    >
      {/* After a change request the task waits on the lead, not on you,
          until its stage changes (D37). */}
      {!compact && (
        <span className={`${styles.marker} ${changesRequested ? styles.marker_changes : styles.marker_awaiting}`}>
          {!changesRequested
            ? t("approval.awaiting")
            : t(requestedBySomeoneElse ? "approval.other_asked_for_changes" : "approval.you_asked_for_changes")}
        </span>
      )}
      {changesRequested && (
        <p className={compact ? boardStyles.approvalNote : styles.approvalNote} title={changesRequested}>
          {t(requestedBySomeoneElse ? "approval.changes_requested_theirs" : "approval.changes_requested", {
            note: changesRequested,
          })}
        </p>
      )}
      {!asking && (
        <div className={compact ? boardStyles.approvalRow : styles.approvalActions}>
          {actionId !== null && (
          <button
            type="button"
            className={compact ? boardStyles.linkAction : `${styles.btn} ${styles.btnPrimary}`}
            disabled={busy}
            onClick={approve}
            aria-label={t("approval.approve_aria", { title: taskTitle })}
          >
            {mergeAfterApproval && deliveryMode !== "integration_branch" && compact
              ? t("approval.approve_merge")
              : t("approval.approve")}
          </button>
          )}
          {compact && actionId !== null && <span aria-hidden="true">·</span>}
          <button
            type="button"
            className={compact ? boardStyles.linkAction : styles.btn}
            disabled={busy}
            onClick={() => setAsking(true)}
            aria-label={t("approval.request_changes_aria", { title: taskTitle })}
          >
            {t("approval.request_changes")}
          </button>
        </div>
      )}
      {asking && (
        <form className={styles.approvalForm} onSubmit={(e) => void send(e)}>
          <textarea
            className={styles.input}
            rows={2}
            value={note}
            onChange={(e) => setNote(e.target.value)}
            maxLength={CHANGE_NOTE_MAX_CHARS}
            placeholder={t("approval.note_placeholder")}
            aria-label={t("approval.note_aria", { title: taskTitle })}
            autoFocus
          />
          <div className={styles.approvalActions}>
            <button type="button" className={styles.btn} onClick={() => setAsking(false)} disabled={busy}>
              {t("common.cancel")}
            </button>
            <button type="submit" className={`${styles.btn} ${styles.btnPrimary}`} disabled={busy || !note.trim()}>
              {t("approval.send")}
            </button>
          </div>
        </form>
      )}
      {error && (
        <p className={styles.inlineError} role="alert">
          {error}
        </p>
      )}
    </div>
  );
}
