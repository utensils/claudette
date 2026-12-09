import { useTranslation } from "react-i18next";
import { Modal } from "../../modals/Modal";
import shared from "../../modals/shared.module.css";

export interface RestoreDialogProps {
  from: number;
  /** The number the restored copy gets. */
  as: number;
  /** The version that is current now; it stays in the history. */
  current: number;
  pending: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}

/** Asks before a restore. The restore adds a version; nothing is overwritten.
 *  The confirm control is disabled while the restore is in flight. */
export function RestoreDialog({ from, as, current, pending, onConfirm, onCancel }: RestoreDialogProps) {
  const { t } = useTranslation("documents");
  const { t: tCommon } = useTranslation("common");
  return (
    <Modal title={t("review.restore_title", { from, to: as })} onClose={pending ? () => {} : onCancel}>
      <p className={shared.hint}>{t("review.restore_body", { from, to: as, current })}</p>
      <div className={shared.actions}>
        <button type="button" className={shared.btn} onClick={onCancel} disabled={pending} autoFocus>
          {tCommon("cancel")}
        </button>
        <button type="button" className={shared.btnPrimary} onClick={onConfirm} disabled={pending}>
          {pending ? t("review.restoring") : t("review.restore", { from, to: as })}
        </button>
      </div>
    </Modal>
  );
}
