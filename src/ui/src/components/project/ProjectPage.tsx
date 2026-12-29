import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { LoadingLabel } from "../ui";
import { useAppStore } from "../../stores/useAppStore";
import { useScmProvider } from "../../hooks/useScmProvider";
import type { Repository } from "../../types/repository";
import type { DashboardEntry, NeedsYouItem } from "../dashboard/dashboardModel";
import { WelcomeEmptyState } from "../layout/WelcomeEmptyState";
import { FactoriesTile } from "../factory/dashboard/FactoriesTile";
import { ActiveWorkspaceStrip } from "./ActiveWorkspaceStrip";
import { ArchivedWorkspacesTab } from "./ArchivedWorkspacesTab";
import { ProjectHeader } from "./ProjectHeader";
import { ProjectTabs } from "./ProjectTabs";
import { RepoIssuesSection } from "./RepoIssuesSection";
import { RepoPullRequestsSection } from "./RepoPullRequestsSection";
import { pullRequestCountLabel } from "./projectPageModel";
import styles from "./ProjectPage.module.css";

export interface ProjectPageProps {
  repo: Repository;
  /** This project's active workspaces, in dashboard order. */
  entries: readonly DashboardEntry[];
  needsYou: readonly NeedsYouItem[];
  creating: boolean;
  onCreateWorkspace: (repoId: string) => void;
  onAddRepository: () => void;
  onOpenWorkspace: (workspaceId: string) => void;
}

/** The page behind a project in the sidebar. Mount it keyed by repo id so
 *  tab, expansion and provider state never carry between projects. */
export function ProjectPage({
  repo,
  entries,
  needsYou,
  creating,
  onCreateWorkspace,
  onAddRepository,
  onOpenWorkspace,
}: ProjectPageProps) {
  const { t } = useTranslation();
  const remote = !!repo.remote_connection_id;
  // SCM lookups run against the local database, which has no remote repos.
  const provider = useScmProvider(remote ? null : repo.id);
  const issuesEnabled = useAppStore((s) => s.projectViewIssuesPrsEnabled);
  const openPrs = useAppStore((s) => s.repoPullRequestsByRepoId[repo.id]?.open);
  const workspaces = useAppStore((s) => s.workspaces);
  const archived = useMemo(
    () =>
      workspaces
        .filter((ws) => ws.repository_id === repo.id && ws.status === "Archived")
        .sort((a, b) => b.created_at.localeCompare(a.created_at)),
    [workspaces, repo.id],
  );
  const empty = entries.length === 0;

  const pullRequests = remote ? (
    <p className={styles.hint}>{t("project_prs_remote")}</p>
  ) : provider === undefined ? (
    <p className={styles.hint}>
      <LoadingLabel />
    </p>
  ) : provider === null ? (
    <p className={styles.hint}>{t("project_prs_no_provider")}</p>
  ) : (
    <RepoPullRequestsSection repoId={repo.id} />
  );

  return (
    <div className={styles.page}>
      <ProjectHeader
        repo={repo}
        provider={provider}
        onNewWorkspace={() => onCreateWorkspace(repo.id)}
        creating={creating}
        primary={!empty}
      />
      {empty ? (
        <WelcomeEmptyState
          repositories={[repo]}
          recentRepoIds={[repo.id]}
          onCreateWorkspace={onCreateWorkspace}
          onAddRepository={onAddRepository}
          creating={creating}
          headingLevel="h2"
          title={t("dashboard_scoped_title", { name: repo.name })}
          subtitle={t("dashboard_scoped_subtitle_empty")}
        />
      ) : (
        <ActiveWorkspaceStrip entries={entries} needsYou={needsYou} onOpen={onOpenWorkspace} />
      )}
      <FactoriesTile repositoryId={repo.id} className={styles.factoriesPanel} />
      {issuesEnabled && provider && <RepoIssuesSection repoId={repo.id} />}
      <ProjectTabs
        label={t("project_tabs_label")}
        tabs={[
          {
            id: "pull-requests",
            label: t("project_tab_pull_requests"),
            count: provider ? pullRequestCountLabel(openPrs) : undefined,
            panel: pullRequests,
          },
          {
            id: "archived",
            label: t("project_tab_archived"),
            count: String(archived.length),
            panel: <ArchivedWorkspacesTab repo={repo} workspaces={archived} />,
          },
        ]}
      />
    </div>
  );
}
