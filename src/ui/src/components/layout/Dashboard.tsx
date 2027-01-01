import { useCallback, useMemo, useEffect } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { PanelHeader } from "../shared/PanelHeader";
import { RightSidebarToggle } from "../shared/PanelToggles";
import { BoundedScrollPane } from "../shared/BoundedScrollPane";
import { StatsStrip, AnalyticsSection } from "../metrics";
import { FactoriesTile } from "../factory/dashboard/FactoriesTile";
import { WelcomeEmptyState } from "./WelcomeEmptyState";
import { UsageLeftCard } from "../usage/UsageLeftCard";
import { useCreateWorkspace } from "../../hooks/useCreateWorkspace";
import { useModelRegistry } from "../chat/useModelRegistry";
import { DashboardHeader } from "../dashboard/DashboardHeader";
import { NeedsYouQueue } from "../dashboard/NeedsYouQueue";
import { ActiveWorkspaces } from "../dashboard/ActiveWorkspaces";
import { ProjectPage } from "../project/ProjectPage";
import { useRangedMetrics, useWorkspaceCosts } from "../dashboard/useDashboardData";
import {
  attentionFlagsByWorkspace,
  cardStatus,
  deriveNeedsYou,
  dashboardMascotPose,
  liveCounts,
  STATUS_ORDER,
  type DashboardEntry,
} from "../dashboard/dashboardModel";
import { sessionsHaveLiveAgents } from "../../utils/liveAgentTasks";
import styles from "./Dashboard.module.css";
import viewStyles from "../dashboard/DashboardView.module.css";

const NO_FLAGS = { question: false, plan: false } as const;

/**
 * The last-activity timestamp of every workspace, in `workspaces` order,
 * as one string. A primitive selector: the dashboard re-renders when an
 * ordering input changes, not on every streamed message.
 */
function selectLastUsedKey(s: {
  workspaces: readonly { id: string; created_at: string }[];
  lastMessages: Record<string, { created_at: string } | undefined>;
}): string {
  return s.workspaces
    .map((ws) => s.lastMessages[ws.id]?.created_at ?? ws.created_at)
    .join("|");
}

export function Dashboard() {
  const { t } = useTranslation();
  const repositories = useAppStore((s) => s.repositories);
  const workspaces = useAppStore((s) => s.workspaces);
  const lastUsedKey = useAppStore(selectLastUsedKey);
  const selectWorkspace = useAppStore((s) => s.selectWorkspace);
  const agentQuestions = useAppStore((s) => s.agentQuestions);
  const planApprovals = useAppStore((s) => s.planApprovals);
  const agentApprovals = useAppStore((s) => s.agentApprovals);
  const subagentControls = useAppStore((s) => s.subagentControls);
  const unreadCompletions = useAppStore((s) => s.unreadCompletions);
  const sessionsByWorkspace = useAppStore((s) => s.sessionsByWorkspace);
  const liveAgentTasks = useAppStore((s) => s.liveAgentTasks);
  const subagentRuns = useAppStore((s) => s.subagentRuns);
  const openModal = useAppStore((s) => s.openModal);
  const addToast = useAppStore((s) => s.addToast);
  const selectedRepositoryId = useAppStore((s) => s.selectedRepositoryId);
  const range = useAppStore((s) => s.dashboardRange);
  const fetchWorkspaceMetricsBatch = useAppStore(
    (s) => s.fetchWorkspaceMetricsBatch
  );
  const registry = useModelRegistry();

  const { ready: metricsReady } = useRangedMetrics(range);

  const repoMap = useMemo(
    () => new Map(repositories.map((r) => [r.id, r])),
    [repositories]
  );
  const repoOrder = useMemo(() => repositories.map((r) => r.id), [repositories]);

  const lastUsedById = useMemo(() => {
    const stamps = lastUsedKey.split("|");
    return new Map(workspaces.map((ws, i) => [ws.id, stamps[i] ?? ws.created_at]));
  }, [workspaces, lastUsedKey]);

  const activeWorkspaces = useMemo(
    () => workspaces.filter((ws) => ws.status === "Active"),
    [workspaces],
  );

  const workspaceIdsKey = useMemo(
    () =>
      activeWorkspaces
        .map((ws) => ws.id)
        .sort()
        .join(","),
    [activeWorkspaces]
  );

  useEffect(() => {
    const ids = workspaceIdsKey ? workspaceIdsKey.split(",") : [];
    fetchWorkspaceMetricsBatch(ids);
    const interval = setInterval(() => {
      fetchWorkspaceMetricsBatch(ids);
    }, 30_000);
    return () => clearInterval(interval);
  }, [workspaceIdsKey, fetchWorkspaceMetricsBatch]);

  const costs = useWorkspaceCosts(workspaceIdsKey, range);

  // The queue lists every pending item from the store's maps; the card
  // glyphs (and so the header count) read the sessions' attention fields
  // through the sidebar row's rule, so a card never disagrees with its row.
  const workflowRuns = useAppStore((s) => s.activeWorkflowRuns);
  const needsYouInput = useMemo(
    () => ({
      workspaces: activeWorkspaces,
      sessionsByWorkspace,
      agentQuestions,
      agentApprovals,
      planApprovals,
      subagentControls,
      workflowRuns,
    }),
    [activeWorkspaces, sessionsByWorkspace, agentQuestions, agentApprovals, planApprovals, subagentControls, workflowRuns],
  );
  const needsYouItems = useMemo(() => deriveNeedsYou(needsYouInput), [needsYouInput]);
  const attention = useMemo(() => attentionFlagsByWorkspace(needsYouInput), [needsYouInput]);

  const entries = useMemo<DashboardEntry[]>(() => {
    const rows = activeWorkspaces.map((ws) => ({
      id: ws.id,
      name: ws.name,
      branch: ws.branch_name,
      repoId: ws.repository_id,
      repoName: repoMap.get(ws.repository_id)?.name ?? "",
      status: cardStatus(
        ws.agent_status,
        attention.get(ws.id) ?? NO_FLAGS,
        unreadCompletions.has(ws.id),
        ws.sleeping,
        sessionsHaveLiveAgents(liveAgentTasks, sessionsByWorkspace[ws.id], subagentRuns),
      ),
      lastUsed: lastUsedById.get(ws.id) ?? ws.created_at,
    }));
    // Attention first, then running, then the rest; newest first within.
    rows.sort((a, b) => {
      const order = STATUS_ORDER.indexOf(a.status) - STATUS_ORDER.indexOf(b.status);
      return order !== 0 ? order : b.lastUsed.localeCompare(a.lastUsed);
    });
    return rows;
  }, [activeWorkspaces, attention, unreadCompletions, lastUsedById, repoMap, liveAgentTasks, subagentRuns, sessionsByWorkspace]);

  // Same buckets as the status chips, so the live line matches them.
  const live = useMemo(() => liveCounts(entries), [entries]);
  const mascotPose = useMemo(() => dashboardMascotPose(entries), [entries]);

  // Repo IDs ranked by most-recent activity (last message anywhere in any workspace
  // for that repo). Drives which project the welcome screen highlights as the
  // suggested target for the primary CTA.
  const recentRepoIds = useMemo(() => {
    const lastUsedByRepo = new Map<string, string>();
    for (const ws of workspaces) {
      const ts = lastUsedById.get(ws.id) ?? ws.created_at;
      const cur = lastUsedByRepo.get(ws.repository_id);
      if (!cur || ts > cur) lastUsedByRepo.set(ws.repository_id, ts);
    }
    return [...lastUsedByRepo.entries()]
      .sort((a, b) => b[1].localeCompare(a[1]))
      .map(([repoId]) => repoId);
  }, [workspaces, lastUsedById]);

  const localRepositories = useMemo(
    () => repositories.filter((r) => !r.remote_connection_id),
    [repositories],
  );

  // "New workspace" in the header targets the most recently used local
  // project, the same one the welcome card suggests.
  const newWorkspaceRepoId = useMemo(() => {
    const local = new Set(localRepositories.map((r) => r.id));
    return recentRepoIds.find((id) => local.has(id)) ?? localRepositories[0]?.id ?? null;
  }, [recentRepoIds, localRepositories]);

  const { create: createWorkspaceForRepo, creating } = useCreateWorkspace();

  const handleCreateForRepo = useCallback(
    async (repoId: string) => {
      try {
        await createWorkspaceForRepo(repoId);
      } catch (e) {
        addToast(t("dashboard_create_failed", { error: e instanceof Error ? e.message : String(e) }));
      }
    },
    [createWorkspaceForRepo, addToast, t],
  );

  const handleNewWorkspace = useCallback(() => {
    if (newWorkspaceRepoId) void handleCreateForRepo(newWorkspaceRepoId);
  }, [newWorkspaceRepoId, handleCreateForRepo]);

  const handleAddRepository = useCallback(() => {
    openModal("addRepo");
  }, [openModal]);

  const handleOpen = useCallback((id: string) => selectWorkspace(id), [selectWorkspace]);

  const workspaceName = useCallback(
    (id: string) => workspaces.find((ws) => ws.id === id)?.name ?? "",
    [workspaces],
  );
  const repoNameForWorkspace = useCallback(
    (id: string) => {
      const ws = workspaces.find((w) => w.id === id);
      return (ws && repoMap.get(ws.repository_id)?.name) ?? t("dashboard_unknown_repo");
    },
    [workspaces, repoMap, t],
  );

  // Project-scoped view: a single repo "selected" (via Cmd+N or repo-header
  // click) replaces the global Dashboard with that project's slice.
  const scopedRepo = useMemo(
    () => (selectedRepositoryId ? repoMap.get(selectedRepositoryId) ?? null : null),
    [selectedRepositoryId, repoMap],
  );

  const scopedEntries = useMemo(
    () => (scopedRepo ? entries.filter((e) => e.repoId === scopedRepo.id) : []),
    [entries, scopedRepo],
  );

  if (scopedRepo) {
    return (
      <div className={styles.dashboard}>
        {/* The row stays for the panel toggles and the window-drag region;
            the project's name is ProjectPage's h1. */}
        <PanelHeader left={null} right={<RightSidebarToggle />} />
        <BoundedScrollPane className={styles.scrollBody}>
          <ProjectPage
            key={scopedRepo.id}
            repo={scopedRepo}
            entries={scopedEntries}
            needsYou={needsYouItems}
            creating={creating}
            onCreateWorkspace={handleCreateForRepo}
            onAddRepository={handleAddRepository}
            onOpenWorkspace={handleOpen}
          />
        </BoundedScrollPane>
      </div>
    );
  }

  if (activeWorkspaces.length === 0) {
    return (
      <div className={styles.dashboard}>
        <PanelHeader
          left={null}
          right={<RightSidebarToggle />}
        />
        <BoundedScrollPane className={styles.scrollBody}>
          <div className={viewStyles.body}>
            {/* No button here: the welcome card below holds the primary. */}
            <DashboardHeader runningCount={0} needYouCount={0} />
            <StatsStrip range={range} loading={!metricsReady} />
            <FactoriesTile />
            <UsageLeftCard />
            <WelcomeEmptyState
              repositories={localRepositories}
              recentRepoIds={recentRepoIds}
              onCreateWorkspace={handleCreateForRepo}
              onAddRepository={handleAddRepository}
              creating={creating}
            />
            <RangedAnalytics ready={metricsReady} />
          </div>
        </BoundedScrollPane>
      </div>
    );
  }

  return (
    <div className={styles.dashboard}>
      {/* The row stays for the panel toggles and the window-drag region;
          the title is DashboardHeader's h1, so the left side is empty. */}
      <PanelHeader
        left={null}
        right={<RightSidebarToggle />}
      />
      <BoundedScrollPane className={styles.scrollBody}>
        <div className={viewStyles.body}>
          <DashboardHeader
            runningCount={live.running}
            needYouCount={live.needYou}
            mascot={mascotPose}
            onNewWorkspace={newWorkspaceRepoId ? handleNewWorkspace : undefined}
            newWorkspaceDisabled={creating}
          />
          <StatsStrip range={range} loading={!metricsReady} />
          <FactoriesTile />
          <NeedsYouQueue
            items={needsYouItems}
            workspaceName={workspaceName}
            repoName={repoNameForWorkspace}
          />
          <UsageLeftCard />
          <ActiveWorkspaces
            entries={entries}
            repoOrder={repoOrder}
            costs={costs}
            registry={registry}
            onOpen={handleOpen}
          />
          <RangedAnalytics ready={metricsReady} />
        </div>
      </BoundedScrollPane>
    </div>
  );
}

/// The analytics section, gated on the same `ready` flag as StatsStrip:
/// until the picked range answers, its panels are held as a placeholder
/// instead of showing the previous range's data. It stays mounted so the
/// section's open/collapsed state survives a range switch.
function RangedAnalytics({ ready }: { ready: boolean }) {
  return (
    <div className={ready ? undefined : styles.analyticsPending} aria-busy={ready ? undefined : true}>
      <AnalyticsSection />
    </div>
  );
}
