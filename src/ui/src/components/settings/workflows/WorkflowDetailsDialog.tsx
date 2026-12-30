import { useState } from "react";
import { useTranslation } from "react-i18next";
import { writeText as clipboardWriteText } from "@tauri-apps/plugin-clipboard-manager";
import type { ListedWorkflow } from "../../../types/workflowDefinitions";
import { Modal } from "../../modals/Modal";
import { Button, Icon } from "../../ui";
import { formatWorkflowError, orderedStepNames, stepSummary } from "./workflowModel";
import styles from "./Workflows.module.css";

interface WorkflowDetailsDialogProps {
  listed: ListedWorkflow;
  onClose: () => void;
  onEdit?: () => void;
  onDuplicate?: () => void;
  onExport?: () => void;
}

export function WorkflowDetailsDialog({
  listed,
  onClose,
  onEdit,
  onDuplicate,
  onExport,
}: WorkflowDetailsDialogProps) {
  const { t } = useTranslation("settings");
  const [showJson, setShowJson] = useState(listed.definition === null);
  const [copied, setCopied] = useState(false);

  const jsonText =
    listed.definition !== null
      ? JSON.stringify(listed.definition, null, 2)
      : (listed.raw_json ?? "");

  const handleCopy = async () => {
    try {
      await clipboardWriteText(jsonText);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    } catch {
      // Fallback to navigator clipboard in test/browser contexts.
      await navigator.clipboard?.writeText(jsonText).catch(() => {});
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    }
  };

  const stepNames = listed.definition ? orderedStepNames(listed.definition) : [];

  return (
    <Modal title={listed.id || t("workflows_untitled", "Workflow")} onClose={onClose} wide>
      <div className={styles.page} data-testid="workflow-details-dialog">
        <div className={styles.toolbar}>
          <span className={styles.badge}>{listed.source}</span>
          {listed.origin_path && <span className={styles.badge}>{listed.origin_path}</span>}
          {listed.shadowed_by && (
            <span className={`${styles.badge} ${styles.badgeWarn}`}>
              {t("workflows_shadowed_by", "Overridden by {{source}}", {
                source: listed.shadowed_by,
              })}
            </span>
          )}
          {listed.definition && (
            <span className={styles.badge}>
              {t("workflows_start_badge", "start: {{step}}", { step: listed.definition.start })}
            </span>
          )}
        </div>

        {listed.issues.length > 0 && (
          <div role="alert">
            {listed.issues.map((issue, idx) => (
              <p key={idx} className={styles.fieldError}>
                {formatWorkflowError(issue)}
              </p>
            ))}
          </div>
        )}

        {listed.definition && (
          <div className={styles.group}>
            <h3 className={styles.groupTitle}>
              {t("workflows_steps_heading", "Steps ({{count}})", { count: stepNames.length })}
            </h3>
            <ol className={styles.stepList}>
              {stepNames.map((name) => {
                const step = listed.definition?.steps[name];
                if (!step) return null;
                const outcomes = "on" in step && step.on ? Object.entries(step.on) : [];
                return (
                  <li key={name} className={styles.stepCard}>
                    <div className={styles.stepHead}>
                      <div className={styles.rowTitleLine}>
                        <span className={styles.rowId}>{name}</span>
                        <span className={styles.badge}>{step.type}</span>
                        <span className={styles.badge}>{step.stage}</span>
                        {step.type === "agents" && step.access === "write" && (
                          <span className={`${styles.badge} ${styles.badgeWarn}`}>write</span>
                        )}
                        {step.type === "agents" && step.max_rounds != null && (
                          <span className={styles.badge}>max_rounds: {step.max_rounds}</span>
                        )}
                        {(step.type === "command" || step.type === "scm") &&
                          step.needs_approval !== false && (
                            <span className={`${styles.badge} ${styles.badgeWarn}`}>
                              needs approval
                            </span>
                          )}
                      </div>
                      <span className={styles.hint}>{stepSummary(step)}</span>
                    </div>
                    {outcomes.length > 0 && (
                      <div className={styles.transitions}>
                        {outcomes.map(([outcome, target]) => (
                          <span key={outcome} className={styles.transitionChip}>
                            <span>{outcome}</span>
                            <span>→</span>
                            <strong>{target}</strong>
                          </span>
                        ))}
                        {step.type === "agents" && step.exhausted && (
                          <span className={styles.transitionChip}>
                            <span>exhausted</span>
                            <span>→</span>
                            <strong>{step.exhausted}</strong>
                          </span>
                        )}
                      </div>
                    )}
                  </li>
                );
              })}
            </ol>
          </div>
        )}

        <div className={styles.group}>
          <div className={styles.groupHead}>
            <Button
              size="sm"
              variant="ghost"
              onClick={() => setShowJson((v) => !v)}
              data-field="workflow-details.toggle-json"
            >
              <Icon name={showJson ? "chevron-down" : "chevron-right"} size={14} />
              <Icon name="code" size={14} />
              <span>{t("workflows_raw_json", "Workflow JSON")}</span>
            </Button>
            <Button size="sm" variant="ghost" onClick={() => void handleCopy()}>
              <Icon name="copy" size={14} />
              <span>{copied ? t("workflows_copied", "Copied") : t("workflows_copy_json", "Copy JSON")}</span>
            </Button>
          </div>
          {showJson && <pre className={styles.codePre}>{jsonText}</pre>}
        </div>

        <div className={styles.foot}>
          {onEdit && (
            <Button size="sm" variant="primary" onClick={onEdit}>
              {t("workflows_edit", "Edit")}
            </Button>
          )}
          {onDuplicate && (
            <Button size="sm" onClick={onDuplicate}>
              {t("workflows_duplicate", "Duplicate")}
            </Button>
          )}
          {onExport && (
            <Button size="sm" onClick={onExport}>
              <Icon name="share" size={14} />
              <span>{t("workflows_export", "Export")}</span>
            </Button>
          )}
          <Button size="sm" variant="ghost" onClick={onClose}>
            {t("common:close", "Close")}
          </Button>
        </div>
      </div>
    </Modal>
  );
}
