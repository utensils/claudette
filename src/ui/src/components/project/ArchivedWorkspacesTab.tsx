import { useCallback, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button, Icon } from "../ui";
import { useAppStore } from "../../stores/useAppStore";
import { restoreWorkspace } from "../../services/tauri";
import type { Repository } from "../../types/repository";
import type { Workspace } from "../../types/workspace";
import styles from "./ProjectPage.module.css";

export function ArchivedWorkspacesTab({
  repo,
  workspaces,
}: {
  repo: Repository;
  /** This project's archived workspaces, newest first. */
  workspaces: readonly Workspace[];
}) {
  const { t } = useTranslation();
  const openModal = useAppStore((s) => s.openModal);
  const addToast = useAppStore((s) => s.addToast);
  const updateWorkspace = useAppStore((s) => s.updateWorkspace);
  const [restoringId, setRestoringId] = useState<string | null>(null);
  const restore = useCallback(
    async (wsId: string) => {
      if (restoringId) return;
      setRestoringId(wsId);
      try {
        const path = await restoreWorkspace(wsId);
        updateWorkspace(wsId, { status: "Active", worktree_path: path });
      } catch (e) {
        addToast(t("dashboard_restore_failed", { error: e instanceof Error ? e.message : String(e) }));
      } finally {
        setRestoringId(null);
      }
    },
    [updateWorkspace, addToast, restoringId, t],
  );

  if (workspaces.length === 0) {
    return <p className={styles.hint}>{t("project_archived_none")}</p>;
  }

  return (
    <div className={styles.archived}>
      {!repo.remote_connection_id && (
        <Button
          size="sm"
          className={styles.cleanUp}
          onClick={() => openModal("bulkCleanupArchived", { repoId: repo.id })}
        >
          {t("dashboard_clean_up")}
        </Button>
      )}
      <ul className={styles.archivedList}>
        {workspaces.map((ws) => (
          <li key={ws.id} className={styles.archivedRow}>
            <span className={styles.archivedBody}>
              <span className={styles.archivedName}>{ws.name}</span>
              <span className={styles.archivedBranch}>
                <Icon name="branch" size={12} />
                {ws.branch_name}
              </span>
            </span>
            <Button
              size="sm"
              variant="ghost"
              icon={<Icon name="reset" size={14} />}
              onClick={() => void restore(ws.id)}
              disabled={restoringId !== null}
              title={t("dashboard_restore_named", { name: ws.name })}
              aria-label={t("dashboard_restore_named", { name: ws.name })}
            >
              {t("dashboard_restore")}
            </Button>
          </li>
        ))}
      </ul>
    </div>
  );
}
