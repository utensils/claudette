import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { SafeTrans } from "../shared/SafeTrans";
import { useAppStore } from "../../stores/useAppStore";
import { deleteWorkspace, loadDiffFiles } from "../../services/tauri";
import { LoadingLabel } from "../ui";
import { deletionLoss, type DeletionLoss } from "./deletionLoss";
import { Modal } from "./Modal";
import shared from "./shared.module.css";
import styles from "./DeleteWorkspaceModal.module.css";

type LossState = { status: "checking" } | { status: "ready"; loss: DeletionLoss } | { status: "unknown" };

export function DeleteWorkspaceModal() {
  const { t } = useTranslation("modals");
  const { t: tCommon } = useTranslation("common");
  const closeModal = useAppStore((s) => s.closeModal);
  const modalData = useAppStore((s) => s.modalData);

  const wsId = modalData.wsId as string;
  const wsName = modalData.wsName as string;
  // Set for an active workspace: before deleting, show what it would lose
  // (commits not on the base branch, uncommitted files).
  const checkLoss = modalData.checkLoss === true;
  const [lossState, setLossState] = useState<LossState>(
    checkLoss ? { status: "checking" } : { status: "unknown" },
  );

  useEffect(() => {
    if (!checkLoss) return;
    let cancelled = false;
    loadDiffFiles(wsId)
      .then((result) => {
        if (!cancelled) setLossState({ status: "ready", loss: deletionLoss(result) });
      })
      .catch(() => {
        // Can't tell: the generic warning above still applies.
        if (!cancelled) setLossState({ status: "unknown" });
      });
    return () => {
      cancelled = true;
    };
  }, [checkLoss, wsId]);

  // Close immediately so deletion runs in the background without blocking the
  // user. The backend commits the DB delete up front (milliseconds) and runs
  // agent/worktree/housekeeping teardown asynchronously; on refusal (e.g.
  // active factory lead) we leave the row intact and surface a toast.
  const handleDelete = () => {
    closeModal();
    void deleteWorkspace(wsId).then(
      () => {
        useAppStore.getState().removeWorkspace(wsId);
      },
      (e) => {
        console.error("Failed to delete workspace:", e);
        useAppStore
          .getState()
          .addToast(t("delete_workspace_failed", { error: String(e) }));
      },
    );
  };

  return (
    <Modal title={t("delete_workspace_title")} onClose={closeModal}>
      <div className={shared.warning}>
        <SafeTrans
          i18nKey="delete_workspace_warning"
          ns="modals"
          values={{ name: wsName }}
          components={{ strong: <strong /> }}
        />
      </div>
      {/* An archived workspace: its worktree is gone, or was kept. */}
      {!checkLoss && <div className={styles.loss}>{t("delete_workspace_kept_note")}</div>}
      {lossState.status === "checking" && (
        <div className={styles.loss}>
          <LoadingLabel label={t("delete_workspace_checking")} />
        </div>
      )}
      {lossState.status === "ready" && <LossSummary loss={lossState.loss} />}
      <div className={shared.actions}>
        <button className={shared.btn} onClick={closeModal}>
          {tCommon("cancel")}
        </button>
        <button className={shared.btnDanger} onClick={handleDelete}>
          {t("delete_workspace_confirm")}
        </button>
      </div>
    </Modal>
  );
}

function LossSummary({ loss }: { loss: DeletionLoss }) {
  const { t } = useTranslation("modals");
  if (loss.commits === 0 && loss.uncommittedFiles === 0) {
    return <div className={styles.loss}>{t("delete_workspace_loss_none")}</div>;
  }
  return (
    <ul className={`${styles.loss} ${styles.lossList}`} aria-label={t("delete_workspace_loss_label")}>
      {loss.commits > 0 && (
        <li>
          <span className={styles.count}>{loss.commits}</span>
          {loss.commits === 1
            ? t("delete_workspace_loss_commits_singular")
            : t("delete_workspace_loss_commits_plural")}
        </li>
      )}
      {loss.uncommittedFiles > 0 && (
        <li>
          <span className={styles.count}>{loss.uncommittedFiles}</span>
          {loss.uncommittedFiles === 1
            ? t("delete_workspace_loss_files_singular")
            : t("delete_workspace_loss_files_plural")}
        </li>
      )}
    </ul>
  );
}
