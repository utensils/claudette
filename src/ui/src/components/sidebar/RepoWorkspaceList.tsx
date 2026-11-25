import { useTranslation } from "react-i18next";
import { FactoryGroup } from "./FactoryGroup";
import { WorkspaceRow, type WorkspaceRowShared } from "./WorkspaceRow";
import type { SidebarNode } from "./sidebarTree";
import styles from "./Sidebar.module.css";

interface SidebarNodeRowProps {
  node: SidebarNode;
  shared: WorkspaceRowShared;
  dragEnabled: boolean;
  /** Hold-Cmd jump number for a visible row (status mode only). */
  jumpNumberFor?: (workspaceId: string) => number | undefined;
}

/** One sidebar entry: a workspace row, or a factory group. */
export function SidebarNodeRow({
  node,
  shared,
  dragEnabled,
  jumpNumberFor,
}: SidebarNodeRowProps) {
  if (node.kind === "factory") {
    return (
      <FactoryGroup
        node={node}
        shared={shared}
        dragEnabled={dragEnabled}
        jumpNumberFor={jumpNumberFor}
      />
    );
  }
  return (
    <WorkspaceRow
      ws={node.workspace}
      shared={shared}
      dragEnabled={dragEnabled}
      jumpNumber={jumpNumberFor?.(node.workspace.id)}
    />
  );
}

interface RepoWorkspaceListProps {
  nodes: readonly SidebarNode[];
  shared: WorkspaceRowShared;
  /** Show the brief pre-slug "creating workspace" placeholder row. */
  creating: boolean;
}

/** The rows under one repo header, drag-reorderable, followed by the
 *  placeholder row shown while a new workspace is being created. */
export function RepoWorkspaceList({
  nodes,
  shared,
  creating,
}: RepoWorkspaceListProps) {
  const { t } = useTranslation("sidebar");
  return (
    <>
      {nodes.map((node) => (
        <SidebarNodeRow
          key={node.kind === "factory" ? node.lead.id : node.workspace.id}
          node={node}
          shared={shared}
          dragEnabled
        />
      ))}
      {/* Show loading workspace while creating */}
      {creating && (
        <div className={`${styles.wsItem} ${styles.wsItemLoading}`}>
          <span className={styles.statusSpinner} aria-hidden="true">
            <span className={styles.statusSpinnerRing} />
          </span>
          <div className={styles.wsInfo}>
            <span className={`${styles.wsName} ${styles.wsNamePlaceholder}`}>
              {t("creating_workspace")}
            </span>
          </div>
        </div>
      )}
    </>
  );
}
