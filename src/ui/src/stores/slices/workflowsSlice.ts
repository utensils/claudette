import type { StateCreator } from "zustand";
import { leaveSettingsSection } from "../../hooks/useSettingsLeaveGuard";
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
  /** A bot the Bots settings should open a new one for; `edits` when a step
   *  that writes names it. */
  newBotRequest: { handle: string; edits: boolean } | null;
  requestNewBot: (handle: string, edits: boolean) => void;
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
  requestNewBot: (handle, edits) => {
    const show = {
      settingsOpen: true,
      schedulerOpen: false,
      documentsOpen: false,
      workflowsOpen: false,
      claudetteChatOpen: false,
    };
    // Set only as Bots comes on screen: a request the open section's guard
    // turns down must not open a form later.
    const go = () =>
      set({ ...show, settingsSection: "bots", settingsFocus: null, newBotRequest: { handle, edits } });
    if (get().settingsSection === "bots") go();
    // Settings may be mounted but hidden: show it, so the question can be seen.
    else if (leaveSettingsSection(go)) set(show);
  },
  clearNewBotRequest: () => set({ newBotRequest: null }),
});
