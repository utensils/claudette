import { useState } from "react";
import { useTranslation } from "react-i18next";
import {
  appChatAcceptFactoryProposal,
  appChatDismissFactoryProposal,
  type AppChatFactoryProposal,
} from "../../services/tauri/appChat";
import { useAppStore } from "../../stores/useAppStore";
import { Button, Icon, LoadingLabel, Surface } from "../ui";
import styles from "./ClaudetteChat.module.css";

export function AppChatProposalCard({
  proposal,
}: {
  proposal: AppChatFactoryProposal;
}) {
  const { t } = useTranslation("appChat");
  const [luaExpanded, setLuaExpanded] = useState(false);
  const [busyAction, setBusyAction] = useState<"start" | "draft" | "dismiss" | null>(null);
  const [acceptedWorkspaceId, setAcceptedWorkspaceId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const factories = useAppStore((s) => s.factories);
  const loadFactories = useAppStore((s) => s.loadFactories);
  const selectWorkspace = useAppStore((s) => s.selectWorkspace);
  const closeClaudetteChat = useAppStore((s) => s.closeClaudetteChat);
  const closeClaudetteChatDrawer = useAppStore((s) => s.closeClaudetteChatDrawer);

  const handleAccept = async (startImmediately: boolean) => {
    setBusyAction(startImmediately ? "start" : "draft");
    setError(null);
    try {
      const result = await appChatAcceptFactoryProposal(proposal.id, startImmediately);
      setAcceptedWorkspaceId(result.lead_workspace_id);
      void loadFactories().catch(() => {});
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyAction(null);
    }
  };

  const handleDismiss = async () => {
    setBusyAction("dismiss");
    setError(null);
    try {
      await appChatDismissFactoryProposal(proposal.id);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyAction(null);
    }
  };

  const handleOpenFactory = () => {
    const factory = proposal.factory_id
      ? factories.find((f) => f.id === proposal.factory_id)
      : null;
    const targetWorkspaceId = acceptedWorkspaceId ?? factory?.lead_workspace_id ?? null;
    if (targetWorkspaceId) {
      selectWorkspace(targetWorkspaceId);
      closeClaudetteChat();
      closeClaudetteChatDrawer();
    }
  };

  const canOpenFactory = Boolean(
    acceptedWorkspaceId ??
      (proposal.factory_id
        ? factories.find((f) => f.id === proposal.factory_id)?.lead_workspace_id
        : null),
  );

  return (
    <Surface level={2} className={styles.proposalCard} data-testid="app-chat-proposal-card">
      <div className={styles.proposalHeader}>
        <div className={styles.proposalTitleRow}>
          <Icon name="workflow" size={16} />
          <h3 className={styles.proposalTitle}>
            {proposal.name?.trim() || t("proposal_untitled")}
          </h3>
        </div>
        <span
          className={`${styles.statusPill} ${
            proposal.status === "accepted"
              ? styles.statusPillAccepted
              : proposal.status === "dismissed"
                ? styles.statusPillDismissed
                : ""
          }`}
        >
          {proposal.status === "accepted"
            ? t("proposal_status_accepted")
            : proposal.status === "dismissed"
              ? t("proposal_status_dismissed")
              : t("proposal_status_open")}
        </span>
      </div>

      <div className={styles.proposalMeta}>
        <span>{proposal.repository_name}</span>
        {proposal.tasks.length > 0 && (
          <span>{t("proposal_task_count", { count: proposal.tasks.length })}</span>
        )}
        {proposal.max_workers !== null && (
          <span>{t("proposal_max_workers", { count: proposal.max_workers })}</span>
        )}
        {proposal.recipe_template && <span>{proposal.recipe_template}</span>}
      </div>

      <p className={styles.proposalGoal}>{proposal.goal}</p>
      {proposal.reason && <p className={styles.proposalReason}>{proposal.reason}</p>}

      {proposal.tasks.length > 0 && (
        <ol className={styles.taskList}>
          {proposal.tasks.map((task, idx) => (
            <li key={`${idx}-${task.title}`} className={styles.taskItem}>
              <span className={styles.taskIndex}>{idx + 1}.</span>
              <span className={styles.taskTitle}>{task.title}</span>
              {task.risk === "risky" && (
                <span className={styles.riskTag}>{t("proposal_risk_risky")}</span>
              )}
            </li>
          ))}
        </ol>
      )}

      {proposal.workflow_lua && (
        <div>
          <button
            type="button"
            className={styles.collapsibleToggle}
            aria-expanded={luaExpanded}
            onClick={() => setLuaExpanded((v) => !v)}
          >
            <Icon name="code" size={14} />
            <span>{t("proposal_lua_workflow")}</span>
            <Icon name={luaExpanded ? "chevron-down" : "chevron-right"} size={14} />
          </button>
          {luaExpanded && <pre className={styles.codePre}>{proposal.workflow_lua}</pre>}
        </div>
      )}

      {error && (
        <div className={styles.errorBanner} role="alert">
          <Icon name="warning" size={14} />
          <span>{error}</span>
        </div>
      )}

      {proposal.status === "open" && (
        <div className={styles.proposalActions}>
          <Button
            variant="primary"
            size="sm"
            disabled={busyAction !== null}
            onClick={() => void handleAccept(true)}
          >
            {busyAction === "start" ? (
              <LoadingLabel label={t("proposal_creating")} />
            ) : (
              t("proposal_create_and_start")
            )}
          </Button>
          <Button
            variant="secondary"
            size="sm"
            disabled={busyAction !== null}
            onClick={() => void handleAccept(false)}
          >
            {busyAction === "draft" ? (
              <LoadingLabel label={t("proposal_creating")} />
            ) : (
              t("proposal_create_draft")
            )}
          </Button>
          <Button
            variant="ghost"
            size="sm"
            disabled={busyAction !== null}
            onClick={() => void handleDismiss()}
          >
            {t("proposal_dismiss")}
          </Button>
        </div>
      )}

      {proposal.status === "accepted" && canOpenFactory && (
        <div className={styles.proposalActions}>
          <Button
            variant="secondary"
            size="sm"
            icon={<Icon name="arrow-up-right" size={14} />}
            onClick={handleOpenFactory}
          >
            {t("proposal_open_factory")}
          </Button>
        </div>
      )}
    </Surface>
  );
}
