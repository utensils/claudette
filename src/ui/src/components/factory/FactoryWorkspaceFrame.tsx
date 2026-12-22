import { useMemo, useRef, type ReactNode } from "react";
import { useAppStore } from "../../stores/useAppStore";
import type { FactoryViewTab } from "../../stores/slices/factorySlice";
import { FactoryBreadcrumb } from "./FactoryBreadcrumb";
import { FactoryHeader } from "./FactoryHeader";
import { placementForWorkspace } from "./factoryModel";
import { LazyFactoryView, lazyView } from "./lazyView";
import { RightSidebarToggleHost } from "../shared/PanelToggles";
import styles from "./FactoryView.module.css";

// Only a factory lead's workspace shows these; loaded the first time one is
// opened, so they cost nothing at startup.
// A chunk that fails to load shows a retry in its layer, not the app's
// root error screen.
const FactoryOverview = lazyView(() =>
  import("./overview/FactoryOverview").then((m) => m.FactoryOverview),
);
const FactoryBoard = lazyView(() => import("./FactoryBoard").then((m) => m.FactoryBoard));
const FactoryTracks = lazyView(() => import("./tracks/FactoryTracks").then((m) => m.FactoryTracks));
const FactoryDashboard = lazyView(() =>
  import("./dashboard/FactoryDashboard").then((m) => m.FactoryDashboard),
);

/** A view layered over the chat area. Hidden with `visibility`, never
 *  `display: none`, so its scroll position and local state survive. */
function ViewLayer({
  name,
  visible,
  view,
  children,
}: {
  name: Exclude<FactoryViewTab, "chat">;
  visible: boolean;
  view: { reset: () => void };
  children: ReactNode;
}) {
  return (
    <div
      className={visible ? styles.boardLayer : `${styles.boardLayer} ${styles.boardLayerHidden}`}
      data-factory-board-layer={name === "board" ? (visible ? "visible" : "hidden") : undefined}
      data-factory-view-layer={name}
      data-visible={visible ? "true" : "false"}
      aria-hidden={visible ? undefined : true}
    >
      <LazyFactoryView views={[view]}>{children}</LazyFactoryView>
    </div>
  );
}

/**
 * Wraps the workspace's chat pane. `children` (the chat) is rendered in the
 * same place for every workspace, so switching between an ordinary, a lead
 * and a worker workspace never remounts it. An ordinary workspace gets
 * nothing but wrappers that generate no box (`display: contents`), so the
 * chat lays out exactly as a direct child of the pane; a lead workspace gets the
 * factory header and, on the Overview, Board, Tracks or Dashboard tab, that view in
 * the chat's place with the chat kept mounted and laid out; a worker gets a
 * breadcrumb. The board is always mounted; Overview, Tracks and Dashboard mount the
 * first time they are opened for a factory and then stay mounted.
 */
export function FactoryWorkspaceFrame({ children }: { children: ReactNode }) {
  const selectedWorkspaceId = useAppStore((s) => s.selectedWorkspaceId);
  const factories = useAppStore((s) => s.factories);
  const tasksByFactory = useAppStore((s) => s.tasksByFactory);
  const viewTab = useAppStore((s) => s.factoryViewTab);
  const setFactoryViewTab = useAppStore((s) => s.setFactoryViewTab);
  // Which secondary views have been opened, per factory: UI-only, never persisted.
  const opened = useRef(new Map<string, Set<FactoryViewTab>>());

  const placement = useMemo(
    () => placementForWorkspace(selectedWorkspaceId, factories, tasksByFactory),
    [selectedWorkspaceId, factories, tasksByFactory],
  );

  const lead = placement?.kind === "lead" ? placement.factory : null;
  const tab: FactoryViewTab = lead ? (viewTab[lead.id] ?? "overview") : "chat";
  const chatHidden = tab !== "chat";

  let seen: Set<FactoryViewTab> | undefined;
  if (lead) {
    seen = opened.current.get(lead.id);
    if (!seen) {
      seen = new Set();
      opened.current.set(lead.id, seen);
    }
    seen.add(tab);
  }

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
      <div className={placement ? styles.body : styles.bodyPlain} data-factory-frame={placement?.kind ?? "none"}>
        <div
          className={chatHidden ? styles.chatSlotHidden : styles.chatSlot}
          data-factory-chat-slot={chatHidden ? "hidden" : "visible"}
          aria-hidden={chatHidden ? true : undefined}
        >
          {/* Always mounted with a boolean prop so switching between ordinary,
              lead, and worker workspaces never remounts `children` (the chat). */}
          <RightSidebarToggleHost owned={lead !== null}>
            {children}
          </RightSidebarToggleHost>
        </div>
        {lead && (
          <>
            {seen?.has("overview") && (
              <ViewLayer name="overview" visible={tab === "overview"} view={FactoryOverview}>
                <FactoryOverview key={lead.id} factoryId={lead.id} />
              </ViewLayer>
            )}
            <ViewLayer name="board" visible={tab === "board"} view={FactoryBoard}>
              <FactoryBoard key={lead.id} factoryId={lead.id} />
            </ViewLayer>
            {seen?.has("tracks") && (
              <ViewLayer name="tracks" visible={tab === "tracks"} view={FactoryTracks}>
                <FactoryTracks key={lead.id} factoryId={lead.id} visible={tab === "tracks"} />
              </ViewLayer>
            )}
            {seen?.has("dashboard") && (
              <ViewLayer name="dashboard" visible={tab === "dashboard"} view={FactoryDashboard}>
                <FactoryDashboard key={lead.id} factoryId={lead.id} visible={tab === "dashboard"} />
              </ViewLayer>
            )}
          </>
        )}
      </div>
    </>
  );
}
