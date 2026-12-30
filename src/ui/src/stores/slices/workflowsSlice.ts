import type { StateCreator } from "zustand";
import type { AppState } from "../useAppStore";

/** The Workflows page. UI state only, never persisted. */
export interface WorkflowsSlice {
  workflowsOpen: boolean;
  openWorkflows: () => void;
  closeWorkflows: () => void;
  /** The repository picked on the page; null follows the one in view. */
  workflowsRepositoryId: string | null;
  setWorkflowsRepositoryId: (id: string | null) => void;
  /** The row whose page is shown, or null for the list. */
  workflowsSelected: string | null;
  selectWorkflow: (key: string | null) => void;
  /** An editor is open, so the page stays mounted while hidden. */
  workflowsEditing: boolean;
  setWorkflowsEditing: (editing: boolean) => void;
  /** A bot handle the Bots settings should open a new bot for. */
  newBotRequest: string | null;
  requestNewBot: (handle: string) => void;
  clearNewBotRequest: () => void;
}

export const createWorkflowsSlice: StateCreator<AppState, [], [], WorkflowsSlice> = (set, get) => ({
  workflowsOpen: false,
  openWorkflows: () =>
    set({
      workflowsOpen: true,
      workflowsSelected: null,
      settingsOpen: false,
      schedulerOpen: false,
      documentsOpen: false,
      claudetteChatOpen: false,
    }),
  closeWorkflows: () => set({ workflowsOpen: false }),
  workflowsRepositoryId: null,
  setWorkflowsRepositoryId: (id) => set({ workflowsRepositoryId: id }),
  workflowsSelected: null,
  selectWorkflow: (key) => set({ workflowsSelected: key }),
  workflowsEditing: false,
  setWorkflowsEditing: (editing) => set({ workflowsEditing: editing }),
  newBotRequest: null,
  requestNewBot: (handle) => {
    set({ newBotRequest: handle });
    get().openSettings("bots");
  },
  clearNewBotRequest: () => set({ newBotRequest: null }),
});
