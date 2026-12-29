import { memo, useMemo, type MouseEvent, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Icon } from "../ui";
import { useAppStore } from "../../stores/useAppStore";
import { isAgentBusy } from "../../utils/agentStatus";
import { useNeedsYouCount } from "../factory/overview/useNeedsYouCount";
import type { Workspace } from "../../types/workspace";
import type { WorkspaceRowProps } from "./WorkspaceRow";
import {
  activeRunForTask,
  factoryRollup,
  needsAttentionFrom,
  type FactoryChild,
  type SidebarNode,
} from "./sidebarTree";
import styles from "./Sidebar.module.css";

type FactoryNode = Extract<SidebarNode, { kind: "factory" }>;

/** How a row of the sidebar is drawn: the sidebar supplies the row state
 *  (selection, drag, rename) and actions; a factory adds its variants. */
export type SidebarRowRenderer = (
  ws: Workspace,
  opts: {
    dragEnabled: boolean;
    jumpNumber?: number;
    lead?: WorkspaceRowProps["lead"];
    child?: WorkspaceRowProps["child"];
  },
) => ReactNode;

interface FactoryGroupProps {
  node: FactoryNode;
  renderRow: SidebarRowRenderer;
  /** The group drags as a unit by its lead workspace. Off in status mode. */
  dragEnabled: boolean;
  /** Hold-Cmd jump number for a visible row, when it has one. */
  jumpNumberFor?: (workspaceId: string) => number | undefined;
}

/**
 * One factory in the sidebar: the lead workspace as the parent row (factory
 * name, running and needs-attention pills, collapse toggle) and its worker
 * workspaces as children. Collapsed by default; a collapsed group still
 * shows the pills, so it never hides that something needs the user.
 */
export const FactoryGroup = memo(function FactoryGroup({
  node,
  renderRow,
  dragEnabled,
  jumpNumberFor,
}: FactoryGroupProps) {
  const { t } = useTranslation("sidebar");
  const { t: tFactory } = useTranslation("factory");
  const { factory, lead, children } = node;
  const expanded = useAppStore((s) => !!s.factoryExpanded[factory.id]);
  const toggleFactoryExpanded = useAppStore((s) => s.toggleFactoryExpanded);
  const expandFactory = useAppStore((s) => s.expandFactory);
  const selectWorkspace = useAppStore((s) => s.selectWorkspace);
  const openFactoryPortfolio = useAppStore((s) => s.openFactoryPortfolio);
  const sessionsByWorkspace = useAppStore((s) => s.sessionsByWorkspace);
  const runs = useAppStore((s) => s.runsByFactory[factory.id]);
  const agentBackends = useAppStore((s) => s.agentBackends);
  const unreadCompletions = useAppStore((s) => s.unreadCompletions);
  const needsYou = useNeedsYouCount(factory.id);

  const rollup = useMemo(
    () =>
      factoryRollup(
        node,
        needsAttentionFrom(sessionsByWorkspace),
        (ws) => unreadCompletions.has(ws.id) && !isAgentBusy(ws.agent_status),
        runs,
      ),
    [node, sessionsByWorkspace, unreadCompletions, runs],
  );

  const toggleLabel = expanded
    ? t("factory_collapse_aria", { name: factory.name })
    : t("factory_expand_aria", { name: factory.name });

  // A click on a roll-up pill is the user asking to see that workspace, so
  // open the group when the target is inside it.
  const jumpTo = (target: Workspace | null) => {
    if (!target) return;
    if (target.id !== lead.id) expandFactory(factory.id);
    selectWorkspace(target.id);
  };

  const childProps = (child: FactoryChild) => {
    const run = activeRunForTask(runs, child.task.id);
    const stage = tFactory(`stage.${child.task.stage}`);
    if (!run) return { title: child.task.title, chip: stage };
    const running = run.status === "running";
    const backend = run.backend_id
      ? (agentBackends.find((b) => b.id === run.backend_id)?.label ?? run.backend_id)
      : null;
    const role = tFactory(`role_kind.${run.role_kind}`);
    return {
      title: child.task.title,
      chip: backend ? `${role} · ${backend}` : role,
      chipTitle: stage,
      running,
    };
  };

  const chevron = (
    <button
      type="button"
      className={styles.chevron}
      onClick={(e) => {
        e.stopPropagation();
        toggleFactoryExpanded(factory.id);
      }}
      aria-label={toggleLabel}
      aria-expanded={expanded}
    >
      {expanded ? <Icon name="chevron-down" size={12} /> : <Icon name="chevron-right" size={12} />}
    </button>
  );

  // The pill counts workspaces with a session needing attention; the factory's
  // Overview counts what waits on the owner. Say so when both are known.
  const attentionLabel = t("factory_attention_pill_aria", { name: factory.name });
  const attentionNote =
    needsYou === null ? undefined : t("factory_attention_pill_needs_you", { attention: rollup.attention, needs: needsYou });

  const pills = (
    <>
      {rollup.running > 0 && (
        <span className={`${styles.factoryPill} ${styles.factoryPillRunning}`}>
          {t("factory_running_pill", { count: rollup.running })}
        </span>
      )}
      {rollup.attention > 0 && (
        <button
          type="button"
          className={`${styles.factoryPill} ${styles.factoryPillAttention}`}
          onClick={(e) => {
            e.stopPropagation();
            jumpTo(rollup.firstAttention);
          }}
          aria-label={attentionNote ? `${attentionLabel}. ${attentionNote}` : attentionLabel}
          title={attentionNote}
        >
          {t("factory_attention_pill", { count: rollup.attention })}
        </button>
      )}
      {rollup.unread > 0 && (
        <button
          type="button"
          className={`${styles.factoryPill} ${styles.factoryPillDone}`}
          onClick={(e) => {
            e.stopPropagation();
            jumpTo(rollup.firstUnread);
          }}
          aria-label={t("factory_unread_pill_aria", { name: factory.name })}
        >
          {t("factory_unread_pill", { count: rollup.unread })}
        </button>
      )}
      {!expanded && (
        <span className={`${styles.factoryPill} ${styles.factoryPillCount}`}>
          {t("factory_workspace_count", { count: rollup.total })}
        </span>
      )}
    </>
  );

  // A click on the header (not on its chevron or pills, which are buttons)
  // opens this project's all-factories page instead of selecting the lead
  // workspace. The lead stays reachable from a row of that page, from the
  // attention pill, and from the sidebar's other routes to a workspace.
  const onHeaderClickCapture = (e: MouseEvent<HTMLDivElement>) => {
    if ((e.target as HTMLElement).closest("button")) return;
    e.stopPropagation();
    openFactoryPortfolio(factory.repository_id);
  };

  return (
    <div className={styles.factoryGroup}>
      <div onClickCapture={onHeaderClickCapture} data-factory-header="">
        {renderRow(lead, {
          dragEnabled,
          jumpNumber: jumpNumberFor?.(lead.id),
          lead: { name: factory.name, chevron, pills },
        })}
      </div>
      {expanded && (
        <div role="group" aria-label={t("factory_workers_aria", { name: factory.name })}>
          {children.map((child) =>
            renderRow(child.workspace, {
              dragEnabled: false,
              jumpNumber: jumpNumberFor?.(child.workspace.id),
              child: childProps(child),
            }),
          )}
        </div>
      )}
    </div>
  );
});
