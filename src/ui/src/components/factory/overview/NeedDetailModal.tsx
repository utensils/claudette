import { useState } from "react";
import { AgentStatus, Button } from "../../ui";
import { Modal } from "../../modals/Modal";
import { openUrl } from "../../../services/tauri";
import type { DeliveryMode, NeedItem } from "../../../types/factory";
import { CHANGE_NOTE_MAX_CHARS } from "../ApprovalControls";
import { NeedItemExtra } from "./NeedItemExtra";
import { approveKey, needFullText, needTitle, needView } from "./overviewModel";
import { useNeedActions } from "./useNeedActions";
import { useOverviewFormat } from "./useOverviewFormat";
import styles from "./FactoryOverview.module.css";

interface NeedDetailModalProps {
  factoryId: string;
  deliveryMode: DeliveryMode;
  item: NeedItem;
  primary: boolean;
  waited: string;
  onChanged: () => void;
  onOpenTask: (taskId: string | null) => void;
  onClose: () => void;
}

/**
 * Full-text detail view for a single Needs-you item, with metadata, linked task
 * navigation, and the same inline resolution actions as the Overview row.
 */
export function NeedDetailModal({
  factoryId,
  deliveryMode,
  item,
  primary,
  waited,
  onChanged,
  onOpenTask,
  onClose,
}: NeedDetailModalProps) {
  const { t, td } = useOverviewFormat();
  const [loopAsk, setLoopAsk] = useState(false);
  const { tasks, busy, error, mode, setMode, text, setText, complete, submit, openQuestion } = useNeedActions({
    factoryId,
    item,
    onChanged,
    onResolved: onClose,
  });

  const view = needView(item);
  const title = needTitle(item, tasks);
  const fullText = needFullText(item);

  let modalTitle: string;
  if (view === "approval") {
    modalTitle = t("needs.approve_title", { title: title ?? t("needs.untitled") });
  } else if (view === "question") {
    modalTitle = t("needs.question_title", { title: title ?? t("needs.untitled") });
  } else if (view === "action") {
    modalTitle = t("needs.detail_action_title");
  } else {
    modalTitle = t("needs.title");
  }

  let approvalNote: string | null = null;
  if (view === "approval") {
    if (item.review && item.review.reviewers > 0) {
      const blocking = item.review.open_blocking ?? item.review.blocking;
      approvalNote = t(blocking > 0 ? "needs.review_blocking" : "needs.review_clean", {
        count: item.review.reviewers,
        blocking,
      });
    }
    if (item.merge_after_approval && deliveryMode !== "integration_branch") {
      approvalNote = approvalNote ? `${approvalNote} ${t("needs.merge_note")}` : t("needs.merge_note");
    }
  }

  const handleOpenTask = () => {
    onClose();
    onOpenTask(item.task_id);
  };

  return (
    <Modal title={modalTitle} onClose={onClose} wide bodyScroll>
      <div className={styles.needModal} data-testid="need-detail-modal">
        <div className={styles.needModalMeta}>
          <AgentStatus state="needs-you" decorative />
          <span>{t("needs.waiting_for", { duration: waited })}</span>
          {item.unblocks > 0 && (
            <>
              <span aria-hidden="true">·</span>
              <span>{t("needs.unblocks", { count: item.unblocks })}</span>
            </>
          )}
          {item.task_id && (
            <>
              <span aria-hidden="true">·</span>
              <button type="button" className={styles.titleLink} onClick={handleOpenTask}>
                {title ? t("needs.action_task", { title }) : t("needs.open_task")}
              </button>
            </>
          )}
        </div>

        {fullText && (
          <div className={styles.needModalBody} data-testid="need-detail-body">
            {fullText}
          </div>
        )}

        {approvalNote && <p className={styles.needModalNote}>{approvalNote}</p>}

        <NeedItemExtra factoryId={factoryId} item={item} onAsk={setLoopAsk} />

        {mode !== null && (
          <form className={styles.needForm} onSubmit={(e) => void submit(e)}>
            <textarea
              className={styles.textarea}
              rows={3}
              value={text}
              maxLength={CHANGE_NOTE_MAX_CHARS}
              onChange={(e) => setText(e.target.value)}
              placeholder={t(mode === "changes" ? "needs.changes_placeholder" : "needs.note_placeholder")}
              aria-label={t(mode === "changes" ? "needs.changes_aria" : "needs.note_aria", {
                title: title ?? item.summary,
              })}
              autoFocus
            />
            <div className={styles.needModalFooter}>
              <div className={styles.needModalActions}>
                <Button size="sm" variant="ghost" disabled={busy} onClick={() => setMode(null)}>
                  {t("common.cancel")}
                </Button>
                <Button size="sm" type="submit" disabled={busy || !text.trim()}>
                  {t(mode === "changes" ? "needs.send_changes" : "needs.send_note")}
                </Button>
              </div>
            </div>
          </form>
        )}

        {error && (
          <p className={styles.errorText} role="alert">
            {error}
          </p>
        )}

        {mode === null && (
          <div className={styles.needModalFooter}>
            <div className={styles.needModalActions}>
              {view === "approval" && (
                <>
                  {item.event_id !== null && (
                    <Button
                      size="sm"
                      variant={primary ? "primary" : "secondary"}
                      disabled={busy}
                      onClick={() => void complete(null)}
                      aria-label={td(`${approveKey(item, deliveryMode)}_aria`, { title: title ?? "" })}
                    >
                      {td(approveKey(item, deliveryMode))}
                    </Button>
                  )}
                  {item.task_id && (
                    <Button size="sm" disabled={busy} onClick={() => setMode("changes")}>
                      {t("needs.request_changes")}
                    </Button>
                  )}
                  {item.pr_url && (
                    <Button size="sm" onClick={() => void openUrl(item.pr_url as string).catch(() => {})}>
                      {t("needs.open_pr")}
                    </Button>
                  )}
                </>
              )}
              {view === "question" && (
                <Button size="sm" onClick={openQuestion}>
                  {t("needs.open_session")}
                </Button>
              )}
              {view === "action" && item.event_id !== null && !loopAsk && (
                <>
                  <Button size="sm" disabled={busy} onClick={() => void complete(null)}>
                    {t("needs.mark_done")}
                  </Button>
                  <Button size="sm" variant="ghost" disabled={busy} onClick={() => setMode("note")}>
                    {t("needs.add_note")}
                  </Button>
                </>
              )}
              {view === "other" && (
                <Button size="sm" onClick={handleOpenTask}>
                  {t("needs.open_task")}
                </Button>
              )}
            </div>
            <Button size="sm" variant="ghost" onClick={onClose}>
              {t("common.close")}
            </Button>
          </div>
        )}
      </div>
    </Modal>
  );
}
