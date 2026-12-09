import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { setFactoryTaskReviewLoop } from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import { factoryErrorMessage } from "../../../utils/factoryError";
import type { ReviewLoop } from "../../../types/factory";
import { Modal } from "../../modals/Modal";
import { Button } from "../../ui";
import { ReviewLoopEditor } from "../recipe/ReviewLoopEditor";
import styles from "./Drawer.module.css";

interface LoopOverrideModalProps {
  factoryId: string;
  taskId: string;
  /** The loop in force now: the task's own, else the recipe's. */
  initial: ReviewLoop;
  /** The loop in force is the task's own. */
  overridden: boolean;
  /** Offer "Use the recipe's loop"; defaults to `overridden`. Set when it is not known whether the task has its own loop. */
  canClear?: boolean;
  onClose: () => void;
  /** After a save or a clear that went through. */
  onSaved: () => void;
}

/**
 * The review loop for this one task: the recipe's editor in a modal, saved
 * as the task's own loop, or cleared to go back to the recipe's. Only the
 * owner may do either; a refusal is shown in the modal, which stays open.
 */
export function LoopOverrideModal({ factoryId, taskId, initial, overridden, canClear = overridden, onClose, onSaved }: LoopOverrideModalProps) {
  const { t } = useTranslation("factoryDetail");
  const { t: tc } = useTranslation("factory");
  const [value, setValue] = useState<ReviewLoop>(initial);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Set at once, so a double click sends one command before the buttons render disabled.
  const inFlight = useRef(false);

  const send = async (loop: ReviewLoop | null) => {
    if (inFlight.current) return;
    inFlight.current = true;
    setBusy(true);
    setError(null);
    try {
      await setFactoryTaskReviewLoop(factoryId, taskId, loop);
      await useAppStore.getState().handleFactoryUpdated({ factory_id: factoryId });
      onSaved();
      onClose();
    } catch (err) {
      setError(factoryErrorMessage(err));
    } finally {
      inFlight.current = false;
      setBusy(false);
    }
  };

  return (
    <Modal title={t("loop.modal_title")} onClose={onClose} wide bodyScroll>
      <div className={styles.modalBody}>
        <p className={styles.note}>{t(overridden ? "loop.modal_overridden" : "loop.modal_intro")}</p>
        <ReviewLoopEditor value={value} onChange={setValue} disabled={busy} field="task.loop" />
        {error && (
          <p className={styles.errorText} role="alert">
            {error}
          </p>
        )}
        <div className={styles.modalActions}>
          {canClear && (
            <Button variant="ghost" disabled={busy} onClick={() => void send(null)}>
              {t("loop.use_recipe")}
            </Button>
          )}
          <Button variant="ghost" disabled={busy} onClick={onClose}>
            {tc("common.cancel")}
          </Button>
          <Button variant="primary" disabled={busy} onClick={() => void send(value)}>
            {t("loop.save")}
          </Button>
        </div>
      </div>
    </Modal>
  );
}
