import { Fragment, useState } from "react";
import { useTranslation } from "react-i18next";
import i18n from "../../i18n";
import type {
  CommitEntry,
  DiffFile,
  DiffLayer,
  StagedDiffFiles,
} from "../../types/diff";
import type { DiscardableLayer } from "./DiscardChangesConfirm";
import { useAppStore, selectActiveSessionId } from "../../stores/useAppStore";
import { Button, Icon } from "../ui";
import { changesBaseLabel, changesChurn, splitChangePath } from "./changesSummaryModel";
import { MINUS } from "../../utils/format";
import styles from "./ChangesPanel.module.css";

function isDiscardableLayer(layer: DiffLayer | undefined): layer is DiscardableLayer {
  return layer === "unstaged" || layer === "untracked";
}

export interface ChangesPanelProps {
  workspaceId: string | null;
  diffFiles: DiffFile[];
  diffStagedFiles: StagedDiffFiles | null;
  diffLoading: boolean;
  commitHistory: CommitEntry[] | null;
  diffSelectedFile: string | null;
  diffSelectedLayer: DiffLayer | null;
  diffSelectedCommitHash: string | null;
  /** Stage / unstage / discard are local-only (hidden on remotes). */
  localGitOpsEnabled: boolean;
  /** A git index op is running: every action button is disabled. */
  gitOpInFlight: boolean;
  onOpenDiff: (path: string, layer?: DiffLayer) => void;
  onOpenCommitFile: (file: DiffFile, commitHash: string) => void;
  onOpenFile: (path: string) => void;
  onStage: (path: string) => void;
  onUnstage: (path: string) => void;
  onStageAll: (files: DiffFile[]) => void;
  onUnstageAll: (files: DiffFile[]) => void;
  onRequestDiscard: (file: DiffFile, layer: DiscardableLayer) => void;
  onRequestBulkDiscard: (files: DiffFile[], layer: DiscardableLayer) => void;
  onDiscardContextMenu: (x: number, y: number, file: DiffFile, layer: DiscardableLayer) => void;
}

/**
 * The right sidebar's Changes tab: staged / unstaged / untracked /
 * committed file groups plus the branch's commit history. Data loading,
 * polling and the git index operations stay in `RightSidebar`; this
 * component only renders and reports intent through its callbacks.
 */
export function ChangesPanel({
  workspaceId,
  diffFiles,
  diffStagedFiles,
  diffLoading,
  commitHistory,
  diffSelectedFile,
  diffSelectedLayer,
  diffSelectedCommitHash,
  localGitOpsEnabled,
  gitOpInFlight,
  onOpenDiff,
  onOpenCommitFile,
  onOpenFile,
  onStage,
  onUnstage,
  onStageAll,
  onUnstageAll,
  onRequestDiscard,
  onRequestBulkDiscard,
  onDiscardContextMenu,
}: ChangesPanelProps) {
  const { t } = useTranslation();
  const { t: tChat } = useTranslation("chat");

  const statusLabel = (status: string | { Renamed: { from: string } }) => {
    if (typeof status === "string") {
      return status === "Added"
        ? "A"
        : status === "Modified"
          ? "M"
          : "D";
    }
    return "R";
  };

  const statusColor = (status: string | { Renamed: { from: string } }) => {
    if (typeof status === "string") {
      return status === "Added"
        ? "var(--diff-added-text)"
        : status === "Modified"
          ? "var(--accent-warning)"
          : "var(--diff-removed-text)";
    }
    return "var(--diff-hunk-header)";
  };

  const renderFileRow = (file: DiffFile, layer?: DiffLayer) => {
    const isSelected = diffSelectedFile === file.path
      && (diffSelectedLayer ?? "flat") === (layer ?? "flat");
    const canDiscard = localGitOpsEnabled && isDiscardableLayer(layer);
    const canStage = localGitOpsEnabled && (layer === "unstaged" || layer === "untracked");
    const canUnstage = localGitOpsEnabled && layer === "staged";
    // Deleted files don't exist on disk regardless of layer (staged deletions
    // are already removed by `git rm`; committed deletions are gone from HEAD).
    const canOpenSource = workspaceId != null && file.status !== "Deleted";

    const handleContextMenu = (e: React.MouseEvent) => {
      if (!canDiscard || !isDiscardableLayer(layer)) return;
      e.preventDefault();
      e.stopPropagation();
      onDiscardContextMenu(e.clientX, e.clientY, file, layer);
    };

    const handleDiscardClick = (e: React.MouseEvent) => {
      e.stopPropagation();
      if (!canDiscard || !isDiscardableLayer(layer)) return;
      onRequestDiscard(file, layer);
    };

    const handleStageClick = (e: React.MouseEvent) => {
      e.stopPropagation();
      if (!canStage || gitOpInFlight) return;
      onStage(file.path);
    };

    const handleUnstageClick = (e: React.MouseEvent) => {
      e.stopPropagation();
      if (!canUnstage || gitOpInFlight) return;
      onUnstage(file.path);
    };

    const handleOpenClick = (e: React.MouseEvent) => {
      e.stopPropagation();
      if (!canOpenSource) return;
      onOpenFile(file.path);
    };

    return (
    <div
      key={`${layer ?? "flat"}-${file.path}`}
      className={`${styles.file} ${isSelected ? styles.fileSelected : ""}`}
      onClick={() => onOpenDiff(file.path, layer)}
      onContextMenu={handleContextMenu}
    >
      <span
        className={styles.status}
        style={{ color: statusColor(file.status) }}
      >
        {statusLabel(file.status)}
      </span>
      <span className={styles.path} title={file.path}>
        <span className={styles.fileName}>{splitChangePath(file.path).name}</span>
        {splitChangePath(file.path).dir && (
          <span className={styles.fileDir}>{splitChangePath(file.path).dir}</span>
        )}
      </span>
      {(file.additions != null || file.deletions != null) && (
        <span className={styles.stats}>
          {file.additions != null && (
            <span className={styles.additions}>+{file.additions}</span>
          )}
          {file.deletions != null && (
            <span className={styles.deletions}>{MINUS}{file.deletions}</span>
          )}
        </span>
      )}
      <span className={styles.rowActions}>
        {canOpenSource && (
          <button
            type="button"
            className={styles.rowAction}
            onClick={handleOpenClick}
            title={t("rs_open_in_editor")}
            aria-label={t("rs_open_in_editor")}
          >
            <Icon name="file-edit" size={14} />
          </button>
        )}
        {canStage && (
          <button
            type="button"
            className={styles.rowAction}
            onClick={handleStageClick}
            disabled={gitOpInFlight}
            title={t("rs_stage")}
            aria-label={t("rs_stage")}
          >
            <Icon name="add" size={14} />
          </button>
        )}
        {canUnstage && (
          <button
            type="button"
            className={styles.rowAction}
            onClick={handleUnstageClick}
            disabled={gitOpInFlight}
            title={t("rs_unstage")}
            aria-label={t("rs_unstage")}
          >
            <Icon name="remove" size={14} />
          </button>
        )}
        {canDiscard && (
          <button
            type="button"
            className={`${styles.rowAction} ${styles.rowActionDanger}`}
            onClick={handleDiscardClick}
            disabled={gitOpInFlight}
            title={layer === "untracked" ? t("rs_delete") : t("rs_discard_changes")}
            aria-label={layer === "untracked" ? t("rs_delete") : t("rs_discard_changes")}
          >
            {layer === "untracked" ? (
              <Icon name="delete" size={14} />
            ) : (
              <Icon name="undo" size={14} />
            )}
          </button>
        )}
      </span>
    </div>
    );
  };

  // Determine if we have grouped data to show
  const hasGrouped = diffStagedFiles &&
    (diffStagedFiles.committed.length > 0 ||
     diffStagedFiles.staged.length > 0 ||
     diffStagedFiles.unstaged.length > 0 ||
     diffStagedFiles.untracked.length > 0);

  return (
    <div className={styles.list}>
      {diffFiles.length > 0 && (
        <ChangesSummary workspaceId={workspaceId} diffFiles={diffFiles} onOpenDiff={onOpenDiff} />
      )}
      {diffFiles.length === 0 && diffLoading ? (
        <div className={styles.empty}>{t("rs_loading")}</div>
      ) : diffFiles.length === 0 ? (
        <div className={styles.empty}>{t("rs_no_changes")}</div>
      ) : hasGrouped ? (
        // Key the group block on the active workspace so per-group
        // collapse state (held in FileGroup's local useState) resets
        // when the user switches workspaces — otherwise expanding
        // "Committed" in workspace A would carry into workspace B.
        <Fragment key={workspaceId ?? ""}>
          {(diffStagedFiles!.staged.length > 0 ||
            diffStagedFiles!.unstaged.length > 0 ||
            diffStagedFiles!.untracked.length > 0) && (
            <h3 className={styles.sectionTitle}>{tChat("rail_changes_uncommitted")}</h3>
          )}
          <FileGroup
            label={t("rs_group_staged")}
            files={diffStagedFiles!.staged}
            layer="staged"
            accentColor="var(--text-muted)"
            renderFileRow={renderFileRow}
            onUnstageAll={
              localGitOpsEnabled
                ? () => onUnstageAll(diffStagedFiles!.staged)
                : undefined
            }
            disabled={gitOpInFlight}
          />
          <FileGroup
            label={t("rs_group_unstaged")}
            files={diffStagedFiles!.unstaged}
            layer="unstaged"
            accentColor="var(--accent-warning)"
            renderFileRow={renderFileRow}
            onStageAll={
              localGitOpsEnabled
                ? () => onStageAll(diffStagedFiles!.unstaged)
                : undefined
            }
            onDiscardAll={
              localGitOpsEnabled
                ? () => onRequestBulkDiscard(diffStagedFiles!.unstaged, "unstaged")
                : undefined
            }
            disabled={gitOpInFlight}
          />
          <FileGroup
            label={t("rs_group_untracked")}
            files={diffStagedFiles!.untracked}
            layer="untracked"
            accentColor="var(--text-dim)"
            renderFileRow={renderFileRow}
          />
          {(diffStagedFiles!.committed.length > 0 ||
            (commitHistory != null && commitHistory.length > 0)) && (
            <h3 className={styles.sectionTitle}>{tChat("rail_changes_committed")}</h3>
          )}
          <FileGroup
            label={t("rs_group_committed")}
            files={diffStagedFiles!.committed}
            layer="committed"
            accentColor="var(--diff-added-text)"
            renderFileRow={renderFileRow}
          />
          {commitHistory && commitHistory.length > 0 && (
            <CommitGroup
              commits={commitHistory}
              selectedFile={diffSelectedFile}
              selectedCommitHash={diffSelectedCommitHash}
              canOpenFiles={workspaceId != null}
              onOpenFile={onOpenFile}
              onFileClick={onOpenCommitFile}
            />
          )}
        </Fragment>
      ) : (
        // Fallback: flat list (remote server without staged_files)
        diffFiles.map((file) => renderFileRow(file))
      )}
    </div>
  );
}

/**
 * "vs <base> +N −M" over the change list, with "Commit…" (prefills the
 * active chat's composer with a commit request, since the app has no
 * commit dialog) and "Review diff" (opens the first changed file's diff).
 */
function ChangesSummary({
  workspaceId,
  diffFiles,
  onOpenDiff,
}: {
  workspaceId: string | null;
  diffFiles: DiffFile[];
  onOpenDiff: (path: string, layer?: DiffLayer) => void;
}) {
  const { t } = useTranslation("chat");
  const defaultBranch = useAppStore((s) => {
    if (!workspaceId) return undefined;
    const repoId = s.workspaces.find((w) => w.id === workspaceId)?.repository_id;
    return repoId ? s.defaultBranches[repoId] : undefined;
  });
  const activeSessionId = useAppStore(selectActiveSessionId);
  const base = changesBaseLabel(defaultBranch);
  const { added, removed } = changesChurn(diffFiles);
  // A remote without per-file counts sends none: show no "+0 −0".
  const hasCounts = diffFiles.some((f) => f.additions != null || f.deletions != null);

  const commit = () => {
    if (!workspaceId || !activeSessionId) return;
    const store = useAppStore.getState();
    // Bring the chat forward (closes an active file view; selecting the
    // session dismisses an active diff view) before prefilling it.
    store.clearActiveFileTab(workspaceId);
    store.selectSession(workspaceId, activeSessionId);
    // Appended, so a draft in the composer is kept.
    store.setChatInputAppend(t("rail_changes_commit_prompt"));
  };

  return (
    <div className={styles.summary}>
      <div className={styles.summaryLine}>
        {base && <span className={styles.summaryBase}>{t("rail_changes_vs", { base })}</span>}
        {hasCounts && (
          <>
            <span className={styles.additions}>+{added}</span>
            <span className={styles.deletions}>{MINUS}{removed}</span>
          </>
        )}
      </div>
      <div className={styles.summaryActions}>
        <Button
          size="sm"
          variant="secondary"
          onClick={commit}
          disabled={!workspaceId || !activeSessionId}
          title={t("rail_changes_commit_title")}
        >
          {t("rail_changes_commit")}
        </Button>
        <Button
          size="sm"
          variant="ghost"
          onClick={() => {
            const first = diffFiles[0];
            if (first) onOpenDiff(first.path);
          }}
        >
          {t("rail_changes_review")}
        </Button>
      </div>
    </div>
  );
}

function FileGroup({
  label,
  files,
  layer,
  accentColor,
  renderFileRow,
  onStageAll,
  onUnstageAll,
  onDiscardAll,
  disabled,
}: {
  label: string;
  files: DiffFile[];
  layer: DiffLayer;
  accentColor: string;
  renderFileRow: (file: DiffFile, layer?: DiffLayer) => React.ReactElement;
  onStageAll?: () => void;
  onUnstageAll?: () => void;
  onDiscardAll?: () => void;
  disabled?: boolean;
}) {
  const { t } = useTranslation();
  const [collapsed, setCollapsed] = useState(layer === "committed");

  if (files.length === 0) return null;

  const hasActions = onStageAll != null || onUnstageAll != null || onDiscardAll != null;

  return (
    <div
      className={styles.fileGroup}
      style={{ borderLeftColor: accentColor }}
    >
      <div className={styles.groupHeader}>
        <button
          type="button"
          className={styles.groupToggle}
          onClick={() => setCollapsed(!collapsed)}
        >
          <Icon name="chevron-right"
            size={14}
            className={`${styles.groupChevron} ${!collapsed ? styles.groupChevronOpen : ""}`}
          />
          <span className={styles.groupLabel}>{label}</span>
          <span className={styles.groupCount}>{files.length}</span>
        </button>
        {hasActions && (
          <span className={styles.groupActions}>
            {onStageAll && (
              <button
                type="button"
                className={styles.groupAction}
                onClick={onStageAll}
                disabled={disabled}
                title={t("rs_stage_all")}
                aria-label={t("rs_stage_all")}
              >
                <Icon name="add" size={14} />
              </button>
            )}
            {onUnstageAll && (
              <button
                type="button"
                className={styles.groupAction}
                onClick={onUnstageAll}
                disabled={disabled}
                title={t("rs_unstage_all")}
                aria-label={t("rs_unstage_all")}
              >
                <Icon name="remove" size={14} />
              </button>
            )}
            {onDiscardAll && (
              <button
                type="button"
                className={`${styles.groupAction} ${styles.groupActionDanger}`}
                onClick={onDiscardAll}
                disabled={disabled}
                title={t("rs_discard_all")}
                aria-label={t("rs_discard_all")}
              >
                <Icon name="undo" size={14} />
              </button>
            )}
          </span>
        )}
      </div>
      {!collapsed && files.map((file) => renderFileRow(file, layer))}
    </div>
  );
}

function formatRelativeDate(isoDate: string): string {
  const date = new Date(isoDate);
  const now = new Date();
  const diffMs = now.getTime() - date.getTime();
  const diffDays = Math.floor(diffMs / (1000 * 60 * 60 * 24));
  if (diffDays === 0) return i18n.t("rs_today");
  if (diffDays === 1) return i18n.t("rs_yesterday");
  if (diffDays < 7) return i18n.t("time_ago_days", { n: diffDays });
  if (diffDays < 30) return i18n.t("time_ago_weeks", { n: Math.floor(diffDays / 7) });
  if (diffDays < 365) return i18n.t("time_ago_months", { n: Math.floor(diffDays / 30) });
  return i18n.t("time_ago_years", { n: Math.floor(diffDays / 365) });
}

function CommitGroup({
  commits,
  selectedFile,
  selectedCommitHash,
  canOpenFiles,
  onOpenFile,
  onFileClick,
}: {
  commits: CommitEntry[];
  selectedFile: string | null;
  selectedCommitHash: string | null;
  canOpenFiles: boolean;
  onOpenFile: (path: string) => void;
  onFileClick: (file: DiffFile, commitHash: string) => void;
}) {
  const { t } = useTranslation();
  const [collapsed, setCollapsed] = useState(true);
  const [expandedHashes, setExpandedHashes] = useState<Record<string, boolean>>({});

  const toggleCommit = (hash: string) => {
    setExpandedHashes((prev) => ({ ...prev, [hash]: !prev[hash] }));
  };

  return (
    <div
      className={styles.fileGroup}
      style={{ borderLeftColor: "var(--diff-added-text)" }}
    >
      <button
        className={styles.groupHeader}
        onClick={() => setCollapsed(!collapsed)}
      >
        <Icon name="chevron-right"
          size={14}
          className={`${styles.groupChevron} ${!collapsed ? styles.groupChevronOpen : ""}`}
        />
        <span className={styles.groupLabel}>{t("rs_commits")}</span>
        <span className={styles.groupCount}>{commits.length}</span>
      </button>
      {!collapsed &&
        commits.map((commit) => (
          <div key={commit.hash} className={styles.commitItem}>
            <button
              className={`${styles.commitRow} ${selectedCommitHash === commit.hash && expandedHashes[commit.hash] ? styles.commitRowActive : ""}`}
              onClick={() => toggleCommit(commit.hash)}
            >
              <Icon name="chevron-right"
                size={14}
                className={`${styles.commitChevron} ${expandedHashes[commit.hash] ? styles.groupChevronOpen : ""}`}
              />
              <span className={styles.commitHash}>{commit.short_hash}</span>
              <span className={styles.commitSubject}>{commit.subject}</span>
              <span className={styles.commitDate}>{formatRelativeDate(commit.date)}</span>
            </button>
            {expandedHashes[commit.hash] && (
              <div className={styles.commitFiles}>
                {commit.files.length === 0 ? (
                  <div className={styles.commitNoFiles}>{t("rs_no_file_changes")}</div>
                ) : (
                  commit.files.map((file) => {
                    const isSelected =
                      selectedFile === file.path &&
                      selectedCommitHash === commit.hash;
                    const canOpen = canOpenFiles && file.status !== "Deleted";
                    return (
                      <div
                        key={file.path}
                        className={`${styles.file} ${styles.commitFileRow} ${isSelected ? styles.fileSelected : ""}`}
                        onClick={() => onFileClick(file, commit.hash)}
                      >
                        <span
                          className={styles.status}
                          style={{
                            color:
                              typeof file.status === "string"
                                ? file.status === "Added"
                                  ? "var(--diff-added-text)"
                                  : file.status === "Modified"
                                    ? "var(--accent-warning)"
                                    : "var(--diff-removed-text)"
                                : "var(--diff-hunk-header)",
                          }}
                        >
                          {typeof file.status === "string"
                            ? file.status === "Added"
                              ? "A"
                              : file.status === "Modified"
                                ? "M"
                                : "D"
                            : "R"}
                        </span>
                        <span className={styles.path}>{file.path}</span>
                        {(file.additions != null || file.deletions != null) && (
                          <span className={styles.stats}>
                            {file.additions != null && (
                              <span className={styles.additions}>+{file.additions}</span>
                            )}
                            {file.deletions != null && (
                              <span className={styles.deletions}>{MINUS}{file.deletions}</span>
                            )}
                          </span>
                        )}
                        <span className={styles.rowActions}>
                          {canOpen && (
                            <button
                              type="button"
                              className={styles.rowAction}
                              onClick={(e) => {
                                e.stopPropagation();
                                onOpenFile(file.path);
                              }}
                              title={t("rs_open_in_editor")}
                              aria-label={t("rs_open_in_editor")}
                            >
                              <Icon name="file-edit" size={14} />
                            </button>
                          )}
                        </span>
                      </div>
                    );
                  })
                )}
              </div>
            )}
          </div>
        ))}
    </div>
  );
}
