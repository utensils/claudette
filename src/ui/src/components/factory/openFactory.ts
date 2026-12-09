import { useAppStore } from "../../stores/useAppStore";
import { loadInitialData } from "../../services/tauri";
import type { Factory } from "../../types/factory";

/**
 * Make a just-created factory visible and open its board: put the factory
 * row in the store (not waiting for the debounced `factory-updated` refresh),
 * make sure its lead workspace row is there so selecting it prepares the
 * environment, then select it with the Board tab showing.
 *
 * The lead workspace may not be in the store yet when `create_factory`
 * returns (the `workspaces-changed` event can still be on its way), so a
 * missing row is read from the backend the way `App.tsx` does for an event
 * that arrives without its row. A failed read is not fatal: the event will
 * still add the row, and the selection is applied regardless.
 */
export async function openFactoryBoard(factory: Factory): Promise<void> {
  const store = useAppStore.getState();
  await store.loadFactory(factory.id);
  if (!useAppStore.getState().workspaces.some((w) => w.id === factory.lead_workspace_id)) {
    try {
      const data = await loadInitialData();
      const row = data.workspaces.find((w) => w.id === factory.lead_workspace_id);
      if (row && !useAppStore.getState().workspaces.some((w) => w.id === row.id)) {
        useAppStore.getState().addWorkspace({ ...row, remote_connection_id: null });
      }
    } catch {
      // The workspaces-changed event adds the row; selection below still applies.
    }
  }
  const s = useAppStore.getState();
  s.setFactoryViewTab(factory.id, "board");
  s.expandFactory(factory.id);
  s.selectWorkspace(factory.lead_workspace_id);
}
