import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  approveWorkflowCommands,
  getWorkflowCommands,
} from "../../../services/tauri/workflowDefinitions";
import type { CommandApproval, WorkflowSource } from "../../../types/workflowDefinitions";
import { factoryErrorCode, factoryErrorMessage } from "../../../utils/factoryError";
import { revealHidden } from "../../../utils/revealInvisible";
import { Modal } from "../../modals/Modal";
import { Button } from "../../ui";
import { commandText } from "./startModel";
import styles from "./Start.module.css";

interface ApproveCommandsProps {
  approval: CommandApproval;
  /** The workflow's, as shown. */
  title: string;
  source: WorkflowSource;
  workflowId: string;
  repositoryId: string | null;
  stepName: (id: string) => string;
  onApproved: () => void;
  onClose: () => void;
}

/** The exact commands, and approving exactly those. */
export function ApproveCommands(props: ApproveCommandsProps) {
  const { source, workflowId, repositoryId, stepName, onApproved, onClose } = props;
  const { t } = useTranslation("workflows");
  const { t: tCommon } = useTranslation("common");
  const [approval, setApproval] = useState(props.approval);
  const [busy, setBusy] = useState(false);
  const [changed, setChanged] = useState(false);
  /** The commands the owner said they read, after a change. */
  const [read, setRead] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  // Focus on words, never on Approve: a second press or Enter must not approve
  // what has not been read.
  const intro = useRef<HTMLParagraphElement>(null);
  const warning = useRef<HTMLParagraphElement>(null);
  useEffect(() => {
    if (changed) warning.current?.focus();
    else intro.current?.focus();
  }, [changed, approval.fingerprint]);
  const unread = changed && read !== approval.fingerprint;

  const approve = async () => {
    setBusy(true);
    setError(null);
    try {
      await approveWorkflowCommands(source, workflowId, repositoryId, approval.fingerprint);
      onApproved();
    } catch (err) {
      if (factoryErrorCode(err) === "commands_changed") {
        // Show what they are now. Approving them is a new decision.
        try {
          setApproval(await getWorkflowCommands(source, workflowId, repositoryId));
          setChanged(true);
        } catch (again) {
          setError(factoryErrorMessage(again));
        }
      } else {
        setError(factoryErrorMessage(err));
      }
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal title={t("approval.title")} onClose={onClose} wide bodyScroll>
      <div className={styles.form}>
        <p ref={intro} tabIndex={-1}>
          <bdi className={styles.label}>{props.title}</bdi> ({t(`source.${source}`)})
          <br />
          {t("approval.intro")}
        </p>
        {(changed || approval.status === "outdated") && (
          <p ref={warning} tabIndex={-1} className={styles.warning} role="alert">
            {t("approval.changed")}
          </p>
        )}
        <ul className={styles.commands}>
          {approval.commands.map((command) => (
            <li key={command.step}>
              <span className={styles.label}>
                {revealHidden(command.title ?? stepName(command.step))}
              </span>
              <pre className={styles.command} tabIndex={0}>
                {commandText(command.run)}
              </pre>
              {!command.needs_approval && <p className={styles.hint}>{t("approval.unasked")}</p>}
            </li>
          ))}
        </ul>
        {approval.commands.some((c) => !c.needs_approval) && (
          <p className={styles.warning}>{t("approval.trust")}</p>
        )}
        {error && (
          <p className={styles.error} role="alert">
            {revealHidden(error)}
          </p>
        )}
        {changed && (
          <label className={styles.check}>
            <input
              type="checkbox"
              data-field="approval.read"
              checked={!unread}
              onChange={(e) => setRead(e.target.checked ? approval.fingerprint : null)}
            />
            <span>{t("approval.read")}</span>
          </label>
        )}
        <div className={styles.actions}>
          <Button onClick={onClose}>{tCommon("cancel")}</Button>
          <Button variant="primary" disabled={busy || unread} onClick={() => void approve()}>
            {t("approval.approve")}
          </Button>
        </div>
      </div>
    </Modal>
  );
}
