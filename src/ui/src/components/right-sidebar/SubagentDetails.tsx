import { useAppStore } from "../../stores/useAppStore";
import { useTranslation } from "react-i18next";
import type { AgentDetails } from "../../hooks/mergeSubagentTaskRuns";
import { AgentStatus } from "../ui";
import { subagentStatusState } from "./agentsPanelModel";
import { useNow } from "../../hooks/useNow";
import { agentRecency } from "../../utils/agentSilence";
import styles from "./TaskList.module.css";

type SidebarKey = keyof typeof import("../../locales/en/sidebar.json");

const statusKeys: Record<string, SidebarKey> = {
  starting: "agent_delegated", delegated: "agent_delegated", running: "agent_running",
  needs_approval: "agent_approval", completed: "agent_completed", failed: "agent_failed",
  error: "agent_failed", stopped: "agent_stopped", killed: "agent_stopped",
  disconnected: "agent_disconnected",
};

/** The sidebar string key naming a run status ("Completed", …). */
export function subagentStatusKey(status: string): SidebarKey {
  return statusKeys[status] ?? "agent_unknown";
}

export function SubagentStatus({ status }: { status: string }) {
  const { t } = useTranslation("sidebar");
  // The glyph is decorative: the text label beside it names the state.
  return (
    <span className={styles.agentStatus} data-status={status}>
      <AgentStatus state={subagentStatusState(status)} />
      {t(statusKeys[status] ?? "agent_unknown")}
    </span>
  );
}

function LinkedSessionButton({ sessionId }: { sessionId: string }) {
  const { t } = useTranslation("sidebar");
  const workspaceId = useAppStore((state) => state.selectedWorkspaceId);
  const visible = useAppStore((state) => workspaceId && state.sessionsByWorkspace[workspaceId]
    ?.some((session) => session.id === sessionId && session.status === "Active"));
  if (!workspaceId || !visible) return null;
  return <button className={styles.linkedSession} type="button" onClick={() => {
    const store = useAppStore.getState();
    store.clearActiveFileTab(workspaceId);
    store.selectSession(workspaceId, sessionId);
  }}>{t("agent_open_tab")}</button>;
}

export function SubagentDetails({
  agent,
  hideLastSeen = false,
  hideSummary = false,
}: {
  agent: AgentDetails;
  /** The agent pane already says how long ago the agent was heard from. */
  hideLastSeen?: boolean;
  /** The agent pane already shows the summary as the item's action line. */
  hideSummary?: boolean;
}) {
  const { t, i18n } = useTranslation("sidebar");
  const { t: tc } = useTranslation("chat");
  const now = useNow(false);
  const reportLabel = agent.reportKind === "result" ? "agent_report_result"
    : agent.reportKind === "blocked" ? "agent_report_blocked" : "agent_report_milestone";
  const updated = agent.updatedAt && !hideLastSeen ? new Date(agent.updatedAt) : null;
  const recency = updated ? agentRecency(updated.getTime(), now, false) : null;
  const summary = hideSummary ? null : agent.summary;
  if (!agent.parentLabel && !agent.report && !summary && !agent.linkedSessionId && !updated) return null;
  return (
    <div className={styles.agentDetails}>
      {agent.parentLabel && <span>{t("agent_parent", { name: agent.parentLabel })}</span>}
      {agent.report && <p><strong>{t(reportLabel)}</strong> {agent.report}</p>}
      {summary && <p>{summary}</p>}
      {agent.linkedSessionId && <LinkedSessionButton sessionId={agent.linkedSessionId} />}
      {updated && !Number.isNaN(updated.getTime()) && (
        <time dateTime={agent.updatedAt} title={updated.toLocaleString(i18n.language)}>
          {t("agent_last_seen", {
            when: recency?.kind === "ago"
              ? tc("agent_time_ago", { age: recency.age })
              : tc("agent_time_now"),
          })}
        </time>
      )}
    </div>
  );
}
