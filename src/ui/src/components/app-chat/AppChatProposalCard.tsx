import { useState } from "react";
import { useTranslation } from "react-i18next";
import {
  appChatAcceptFactoryProposal,
  appChatDismissFactoryProposal,
  type AppChatFactoryProposal,
} from "../../services/tauri/appChat";
import { useAppStore } from "../../stores/useAppStore";
import proposalStyles from "../chat/FactoryProposalCard.module.css";
import { Button, Icon, LoadingLabel } from "../ui";
import styles from "./ClaudetteChat.module.css";

const SHOWN_TASKS = 4;

/**
 * Inline factory proposal emitted by Claudette Chat's `claudette_propose_factory`.
 * Uses the same `FactoryProposalCard` layout and styling as workspace chats while
 * preserving Claudette Chat's ephemeral accept/draft/dismiss flow and Lua preview.
 */
export function AppChatProposalCard({
  proposal,
}: {
  proposal: AppChatFactoryProposal;
}) {
  const { t } = useTranslation("appChat");
  const { t: tFactory } = useTranslation("factoryStart");
  const [tasksExpanded, setTasksExpanded] = useState(false);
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

  const shownTasks = tasksExpanded ? proposal.tasks : proposal.tasks.slice(0, SHOWN_TASKS);
  const statusLabel =
    proposal.status === "accepted"
      ? t("proposal_status_accepted")
      : proposal.status === "dismissed"
        ? t("proposal_status_dismissed")
        : t("proposal_status_open");

  return (
    <section
      className={`${proposalStyles.card} ${
        proposal.status === "dismissed" ? proposalStyles.muted : ""
      }`}
      aria-label={proposal.name?.trim() || t("proposal_untitled")}
      data-status={proposal.status}
      data-testid="app-chat-proposal-card"
    >
      <header className={proposalStyles.header}>
        <Icon name="fork" size={14} />
        <span className={proposalStyles.title}>
          {proposal.name?.trim() || t("proposal_untitled")}
        </span>
        <span className={proposalStyles.muted}>{statusLabel}</span>
      </header>

      <div className={proposalStyles.body}>
        <div>
          <span className={proposalStyles.label}>{tFactory("proposal.goal")}</span>
          {proposal.goal}
        </div>

        {proposal.tasks.length > 0 && (
          <div>
            <span className={proposalStyles.label}>
              {t("proposal_task_count", { count: proposal.tasks.length })}
            </span>
            <ul className={proposalStyles.tasks}>
              {shownTasks.map((task, idx) => (
                <li key={`${idx}-${task.title}`} className={proposalStyles.task}>
                  <Icon name="check" size={14} />
                  <span>{task.title}</span>
                  {task.risk === "risky" && (
                    <span className={proposalStyles.riskTag}>
                      <Icon name="warning" size={14} />
                      {t("proposal_risk_risky")}
                    </span>
                  )}
                </li>
              ))}
            </ul>
            {proposal.tasks.length > SHOWN_TASKS && (
              <button
                type="button"
                className={proposalStyles.more}
                aria-expanded={tasksExpanded}
                onClick={() => setTasksExpanded((v) => !v)}
              >
                {tasksExpanded
                  ? tFactory("proposal.show_fewer")
                  : `${tFactory("proposal.more", { count: proposal.tasks.length - SHOWN_TASKS })} · ${tFactory("proposal.see_all")}`}
              </button>
            )}
          </div>
        )}

        <div className={proposalStyles.facts}>
          <span>{proposal.repository_name}</span>
          {proposal.max_workers !== null && (
            <span>{t("proposal_max_workers", { count: proposal.max_workers })}</span>
          )}
          {proposal.recipe_template && <span>{proposal.recipe_template}</span>}
        </div>

        {proposal.reason && <div className={proposalStyles.why}>{proposal.reason}</div>}

        {proposal.workflow_lua && (
          <div>
            <button
              type="button"
              className={styles.luaToggle}
              aria-expanded={luaExpanded}
              onClick={() => setLuaExpanded((v) => !v)}
            >
              <Icon name="code" size={14} />
              <span>{t("proposal_lua_workflow")}</span>
              <Icon name={luaExpanded ? "chevron-down" : "chevron-right"} size={14} />
            </button>
            {luaExpanded && <pre className={styles.luaCodePre}>{proposal.workflow_lua}</pre>}
          </div>
        )}
      </div>

      {error && (
        <div className={proposalStyles.error} role="alert">
          {error}
        </div>
      )}

      {proposal.status === "open" && (
        <footer className={proposalStyles.footer}>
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
        </footer>
      )}

      {proposal.status === "accepted" && canOpenFactory && (
        <footer className={proposalStyles.footer}>
          <Button
            variant="secondary"
            size="sm"
            icon={<Icon name="arrow-up-right" size={14} />}
            onClick={handleOpenFactory}
          >
            {t("proposal_open_factory")}
          </Button>
        </footer>
      )}
    </section>
  );
}
