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
  /** The run whose page is shown over the list, or null. */
  workflowsRunId: string | null;
  /** Whether that page was opened from within Workflows: its back link
   *  returns there, and otherwise closes Workflows. */
  workflowsRunFromPage: boolean;
  /** Use `openWorkflowRun` of `components/workflows/run`. */
  showWorkflowRun: (runId: string) => void;
  leaveWorkflowRun: () => void;
  /** What the owner began to write to a run's question, by run and question
   *  (`draftKey`), so that looking at the chat does not lose it. */
  workflowsRunDrafts: Record<string, { answer: string; text: string }>;
  setWorkflowsRunDraft: (key: string, draft: { answer: string; text: string } | null) => void;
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
      workflowsRunId: null,
      settingsOpen: false,
      schedulerOpen: false,
      documentsOpen: false,
      claudetteChatOpen: false,
    }),
  closeWorkflows: () => set({ workflowsOpen: false }),
  workflowsRepositoryId: null,
  setWorkflowsRepositoryId: (id) => set({ workflowsRepositoryId: id }),
  workflowsSelected: null,
  selectWorkflow: (key) => set({ workflowsSelected: key, workflowsRunId: null }),
  workflowsRunDrafts: {},
  setWorkflowsRunDraft: (key, draft) =>
    set((s) => {
      const drafts = { ...s.workflowsRunDrafts };
      if (draft) drafts[key] = draft;
      else delete drafts[key];
      return { workflowsRunDrafts: drafts };
    }),
  workflowsRunId: null,
  workflowsRunFromPage: false,
  showWorkflowRun: (runId) => {
    const show = () =>
      set((s) => ({
        workflowsOpen: true,
        workflowsRunId: runId,
        // Going from one run's page to another keeps where the first came from.
        workflowsRunFromPage:
          s.workflowsOpen && s.workflowsRunId !== null ? s.workflowsRunFromPage : s.workflowsOpen,
        settingsOpen: false,
        schedulerOpen: false,
        documentsOpen: false,
        claudetteChatOpen: false,
      }));
    // A settings section may hold unsaved edits: show it, so its question can
    // be seen.
    if (leaveSettingsSection(show))
      set({ settingsOpen: true, schedulerOpen: false, documentsOpen: false, claudetteChatOpen: false, workflowsOpen: false });
  },
  leaveWorkflowRun: () =>
    set((s) => ({ workflowsRunId: null, workflowsOpen: s.workflowsRunFromPage })),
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
