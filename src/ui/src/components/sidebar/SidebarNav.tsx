import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { isOnGlobalDashboard } from "../../stores/navigation";
import { AgentStatus } from "../ui";
import {
  liveSessionId,
  liveWorkspaceId,
  summarize,
  taskStatus,
} from "../scheduler/schedulerModel";
import { documentsCountText, scheduledStatus } from "./sidebarNavModel";
import { SidebarNavRow } from "./SidebarNavRow";
import styles from "./Sidebar.module.css";

/** The labelled page rows at the top of the sidebar: Dashboard, Claudette Chat,
 *  Bots, Documents, Workflows, and Scheduled. They stay put while the workspace list scrolls. */
export function SidebarNav() {
  const { t } = useTranslation("sidebar");
  return (
    <nav className={styles.nav} aria-label={t("nav_aria")}>
      <DashboardNavRow />
      <ClaudetteChatNavRow />
      <BotHomeNavRow />
      <DocumentsNavRow />
      <WorkflowsNavRow />
      <ScheduledNavRow />
    </nav>
  );
}

export function ClaudetteChatNavRow() {
  const { t } = useTranslation("sidebar");
  const { t: tCommon } = useTranslation("common");
  const claudetteChatOpen = useAppStore((s) => s.claudetteChatOpen);
  const toggleClaudetteChat = useAppStore((s) => s.toggleClaudetteChat);
  const status = useAppStore((s) => s.appChat.status);

  let shown: ReactNode = null;
  let words: string | undefined;
  let tone: "count" | "needs-you" | "running" = "count";
  if (status === "needs_attention") {
    words = t("nav_claudette_chat_needs_you");
    shown = (
      <>
        <AgentStatus state="needs-you" decorative />
        {words}
      </>
    );
    tone = "needs-you";
  } else if (status === "running") {
    words = tCommon("agent_status_running");
    shown = (
      <>
        <AgentStatus state="running" decorative />
        {words}
      </>
    );
    tone = "running";
  }

  return (
    <SidebarNavRow
      icon="chat"
      label={t("nav_claudette_chat")}
      current={claudetteChatOpen}
      onClick={toggleClaudetteChat}
      status={shown}
      statusLabel={words}
      statusTone={tone}
    />
  );
}

export function DashboardNavRow() {
  const { t } = useTranslation("sidebar");
  const current = useAppStore(isOnGlobalDashboard);
  const goToDashboard = useAppStore((s) => s.goToDashboard);
  return (
    <SidebarNavRow
      icon="dashboard"
      label={t("nav_dashboard")}
      current={current}
      onClick={goToDashboard}
    />
  );
}

function BotHomeNavRow() {
  const { t } = useTranslation("sidebar");
  const open = useAppStore((s) => s.botHomeOpen);
  const openBotHome = useAppStore((s) => s.openBotHome);
  const closeBotHome = useAppStore((s) => s.closeBotHome);
  return (
    <SidebarNavRow
      icon="sub-agent"
      label={t("nav_bots")}
      current={open}
      onClick={open ? closeBotHome : openBotHome}
    />
  );
}

/** Hidden where documents are unavailable. */
export function DocumentsNavRow() {
  const { t } = useTranslation("sidebar");
  const available = useAppStore((s) => s.documentsAvailability?.available === true);
  const documentsOpen = useAppStore((s) => s.documentsOpen);
  const openDocuments = useAppStore((s) => s.openDocuments);
  const closeDocuments = useAppStore((s) => s.closeDocuments);
  const closeDocumentInLibrary = useAppStore((s) => s.closeDocumentInLibrary);
  const total = useAppStore((s) => s.documentsTotalCount);
  if (!available) return null;

  const count = documentsCountText(total);
  return (
    <SidebarNavRow
      icon="docs"
      label={t("nav_documents")}
      current={documentsOpen}
      onClick={() => {
        // The row always lands on the library, not on the last document.
        closeDocumentInLibrary();
        if (documentsOpen) closeDocuments();
        else openDocuments();
      }}
      status={count}
      statusLabel={count ? t("nav_documents_count", { count: total }) : undefined}
    />
  );
}

export function WorkflowsNavRow() {
  const { t } = useTranslation("sidebar");
  const open = useAppStore((s) => s.workflowsOpen);
  const selected = useAppStore((s) => s.workflowsSelected);
  const openWorkflows = useAppStore((s) => s.openWorkflows);
  const closeWorkflows = useAppStore((s) => s.closeWorkflows);
  return (
    <SidebarNavRow
      icon="workflow"
      label={t("nav_workflows")}
      current={open}
      // From one workflow's page the row goes back to the list.
      onClick={() => (open && selected === null ? closeWorkflows() : openWorkflows())}
    />
  );
}

export function ScheduledNavRow() {
  const { t } = useTranslation("sidebar");
  const { t: tCommon } = useTranslation("common");
  const schedulerOpen = useAppStore((s) => s.schedulerOpen);
  const openScheduler = useAppStore((s) => s.openScheduler);
  const closeScheduler = useAppStore((s) => s.closeScheduler);
  const tasks = useAppStore((s) => s.scheduledTasks);
  const sessionsByWorkspace = useAppStore((s) => s.sessionsByWorkspace);

  const summary = summarize(tasks, (task) => {
    const wsId = liveWorkspaceId(task);
    const sid = liveSessionId(task);
    const running =
      !!wsId &&
      !!sid &&
      sessionsByWorkspace[wsId]?.find((s) => s.id === sid)?.agent_status === "Running";
    return taskStatus(task, running);
  });
  const status = scheduledStatus(summary);
  const armed = summary.looping + summary.scheduled;
  // The tooltip keeps the full breakdown the old clock button gave.
  const title =
    armed > 0 || summary.attention > 0
      ? `${t("scheduler")} — ${t("scheduler_status", {
          looping: summary.looping,
          scheduled: summary.scheduled,
          attention: summary.attention,
        })}`
      : t("scheduler");

  let shown: ReactNode = null;
  let words: string | undefined;
  let tone: "count" | "needs-you" | "running" = "count";
  if (status?.kind === "attention") {
    words = t("nav_scheduled_needs_you", { count: status.count });
    shown = words;
    tone = "needs-you";
  } else if (status?.kind === "running") {
    words = tCommon("agent_status_running");
    shown = (
      <>
        <AgentStatus state="running" decorative />
        {words}
      </>
    );
    tone = "running";
  } else if (status?.kind === "armed") {
    words = t("nav_scheduled_armed", { count: status.count });
    shown = String(status.count);
  }

  return (
    <SidebarNavRow
      icon="clock"
      label={t("nav_scheduled")}
      current={schedulerOpen}
      onClick={() => (schedulerOpen ? closeScheduler() : openScheduler())}
      status={shown}
      statusLabel={words}
      statusTone={tone}
      title={title}
    />
  );
}
