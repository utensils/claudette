import { useMemo, type ReactNode } from "react";
import { useAppStore } from "../../stores/useAppStore";
import { FactoryBoard } from "./FactoryBoard";
import { FactoryBreadcrumb } from "./FactoryBreadcrumb";
import { FactoryHeader } from "./FactoryHeader";
import { placementForWorkspace } from "./factoryModel";
import styles from "./FactoryView.module.css";

/**
 * Wraps the workspace's chat pane. `children` (the chat) is rendered in the
 * same place for every workspace, so switching between an ordinary, a lead
 * and a worker workspace never remounts it. An ordinary workspace gets
 * nothing but a layout-transparent wrapper; a lead workspace gets the
 * factory header and, on the Board tab, the board in the chat's place with
 * the chat kept mounted and laid out; a worker gets a breadcrumb.
 */
export function FactoryWorkspaceFrame({ children }: { children: ReactNode }) {
  const selectedWorkspaceId = useAppStore((s) => s.selectedWorkspaceId);
  const factories = useAppStore((s) => s.factories);
  const tasksByFactory = useAppStore((s) => s.tasksByFactory);
  const viewTab = useAppStore((s) => s.factoryViewTab);
  const setFactoryViewTab = useAppStore((s) => s.setFactoryViewTab);

  const placement = useMemo(
    () => placementForWorkspace(selectedWorkspaceId, factories, tasksByFactory),
    [selectedWorkspaceId, factories, tasksByFactory],
  );

  const lead = placement?.kind === "lead" ? placement.factory : null;
  const tab = lead ? (viewTab[lead.id] ?? "board") : "chat";

  return (
    <>
      {lead && (
        <FactoryHeader
          factory={lead}
          tab={tab}
          onTab={(next) => setFactoryViewTab(lead.id, next)}
        />
      )}
      {placement?.kind === "worker" && (
        <FactoryBreadcrumb factory={placement.factory} task={placement.task} />
      )}
      <div className={styles.body}>
        <div
          className={tab === "board" ? styles.chatSlotHidden : styles.chatSlot}
          data-factory-chat-slot={tab === "board" ? "hidden" : "visible"}
          aria-hidden={tab === "board" ? true : undefined}
        >
          {children}
        </div>
        {lead && (
          <div
            className={tab === "board" ? styles.boardLayer : `${styles.boardLayer} ${styles.boardLayerHidden}`}
            data-factory-board-layer={tab === "board" ? "visible" : "hidden"}
            aria-hidden={tab === "board" ? undefined : true}
          >
            <FactoryBoard key={lead.id} factoryId={lead.id} />
          </div>
        )}
      </div>
    </>
  );
}
