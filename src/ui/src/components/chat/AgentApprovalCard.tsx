import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { AgentApproval } from "../../stores/useAppStore";
import { agentOptionName, lastingOptionLabel } from "../../utils/agentOptionName";
import styles from "./PlanApprovalCard.module.css";

interface AgentApprovalCardProps {
  approval: AgentApproval;
  onRespond: (approved: boolean, reason?: string, optionId?: string) => void;
}

const REJECT_KINDS = new Set(["reject_once", "reject_always"]);

export function AgentApprovalCard({ approval, onRespond }: AgentApprovalCardProps) {
  const { t } = useTranslation("chat");
  const [feedback, setFeedback] = useState("");
  const supportsDenyReason = approval.supportsDenyReason ?? true;
  // `{{agent}}` is interpolated by the localized title/description. Pi
  // approvals set `agentLabel = "Pi"`; Codex approvals leave it
  // undefined and the historical "Codex" wording is preserved.
  const agent = approval.agentLabel ?? "Codex";
  const title = t(`agent_approval_${approval.kind}_title`, { agent });
  const description = t(`agent_approval_${approval.kind}_description`, { agent });
  const allowOnceOption = approval.options?.find((opt) => opt.kind === "allow_once");
  const allowAlwaysOption = approval.options?.find((opt) => opt.kind === "allow_always");
  // Nothing allows this just once: a plain Approve is refused by the host
  // (D103), so the agent's own options are offered by name instead.
  // `options` is empty when the agent offered none: only Deny works then.
  const mustChoose = !allowOnceOption && approval.options !== undefined;
  const lastingOptions = mustChoose
    ? (approval.options ?? []).filter((opt) => !REJECT_KINDS.has(opt.kind))
    : [];
  // What it grants comes first, in our words: the name is the agent's, and may
  // say less than it does.
  const lastingLabel = (opt: { kind: string; label: string }) =>
    lastingOptionLabel(
      t(opt.kind === "allow_always" ? "agent_approval_always" : "agent_approval_lasting"),
      opt.label,
    );
  const deny = () => {
    const reason = supportsDenyReason ? feedback.trim() : "";
    onRespond(false, reason || undefined);
  };

  return (
    <div className={styles.card}>
      <div className={styles.label}>{t("agent_approval_label")}</div>

      <div className={styles.description}>
        <strong>{title}</strong>
        <br />
        {description}
      </div>

      {approval.securityWarning && (
        <div className={styles.warningBox} role="alert">
          {approval.securityWarning}
        </div>
      )}

      {approval.details.length > 0 && (
        <div className={styles.permissions}>
          <div className={styles.permLabel}>{t("agent_approval_details")}</div>
          <div className={styles.permList}>
            {approval.details.map((detail, index) => (
              <div
                key={`${detail.labelKey}:${detail.value}:${index}`}
                className={styles.permItem}
              >
                <span className={styles.permTool}>
                  {t(`agent_approval_detail_${detail.labelKey}`)}
                </span>
                <span className={styles.permValue}>{detail.value}</span>
              </div>
            ))}
          </div>
        </div>
      )}

      {mustChoose ? (
        <>
          <div className={styles.description}>
            {t(lastingOptions.length > 0 ? "agent_approval_not_once" : "agent_approval_none")}
          </div>
          <div className={styles.approveRow}>
            {lastingOptions.map((opt, index) => (
              <button
                key={`${index}:${opt.optionId}`}
                type="button"
                className={styles.approveSecondaryBtn}
                onClick={() => onRespond(true, undefined, opt.optionId)}
              >
                {lastingLabel(opt)}
              </button>
            ))}
          </div>
        </>
      ) : allowAlwaysOption && allowOnceOption ? (
        <div className={styles.approveRow}>
          <button
            type="button"
            className={styles.approveBtn}
            onClick={() => onRespond(true, undefined, allowOnceOption.optionId)}
          >
            {agentOptionName(allowOnceOption.label) || t("agent_approval_approve")}
          </button>
          <button
            type="button"
            className={styles.approveSecondaryBtn}
            onClick={() => onRespond(true, undefined, allowAlwaysOption.optionId)}
          >
            {lastingLabel(allowAlwaysOption)}
          </button>
        </div>
      ) : (
        <button
          type="button"
          className={styles.approveBtn}
          onClick={() =>
            allowOnceOption ? onRespond(true, undefined, allowOnceOption.optionId) : onRespond(true)
          }
        >
          {t("agent_approval_approve")}
        </button>
      )}

      <div className={styles.divider}>{t("agent_approval_or_deny")}</div>

      {supportsDenyReason ? (
        <div className={styles.freeformRow}>
          <textarea
            className={styles.freeformInput}
            value={feedback}
            onChange={(e) => setFeedback(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey) {
                e.preventDefault();
                deny();
              }
            }}
            placeholder={t("agent_approval_feedback_placeholder")}
            rows={1}
          />
          <button className={styles.feedbackBtn} onClick={deny}>
            {t("agent_approval_deny")}
          </button>
        </div>
      ) : (
        <button className={styles.denyBtn} onClick={deny}>
          {t("agent_approval_deny")}
        </button>
      )}
    </div>
  );
}
