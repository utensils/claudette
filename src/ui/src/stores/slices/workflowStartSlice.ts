import type { StateCreator } from "zustand";
import type { ActiveWorkflowRun, WorkflowPreflight } from "../../types/workflowRuns";
import type { WorkflowSource } from "../../types/workflowDefinitions";
import type { AppState } from "../useAppStore";

/** `where` for a workspace that is not made yet. */
export const NEW_WORKSPACE = "new";

/** The start form. It lives here because fixing a problem leaves the form, and
 *  what the owner typed must still be there afterwards. */
export interface WorkflowStartForm {
  /** Null until one is picked. */
  workflow: { source: WorkflowSource; id: string } | null;
  repositoryId: string | null;
  /** A workspace's id, or `NEW_WORKSPACE`. */
  where: string;
  /** The chat the form was opened from, or the one of a workspace it made. */
  chat: { workspaceId: string; sessionId: string } | null;
  request: string;
  /** What was typed before and replaced by a newer request, to take back. */
  earlier: string | null;
  /** The owner's own commands, by step. */
  commands: Record<string, string[]>;
  /** A workspace this form made whose workflow did not start. */
  madeWorkspaceId: string | null;
  starting: boolean;
  /** What the last start met. */
  refused: WorkflowPreflight | null;
  error: string | null;
}

export type WorkflowStartOpening = Partial<
  Pick<WorkflowStartForm, "workflow" | "repositoryId" | "where" | "chat" | "request">
>;

export interface WorkflowComment {
  runId: string;
  text: string;
  /** Its question is no longer open, so it cannot be sent. */
  closed?: boolean;
}

export interface WorkflowStartSlice {
  workflowStart: WorkflowStartForm | null;
  /** Fill in the form. Text already typed into it is kept. */
  setUpWorkflowStart: (opening: WorkflowStartOpening) => void;
  updateWorkflowStart: (changes: Partial<WorkflowStartForm>) => void;
  discardWorkflowStart: () => void;

  /** What the owner wrote for a run's question and has not sent, by the
   *  question's `action_id`. */
  workflowComments: Record<string, WorkflowComment>;
  /** Null drops it. */
  setWorkflowComment: (actionId: string, runId: string, comment: string | null) => void;
  /** Mark what was written for a question that is gone. `open` is the run's
   *  question now. */
  keepWorkflowComment: (runId: string, open: string | null) => void;

  /** Every workflow that is not over, in any workspace. */
  activeWorkflowRuns: ActiveWorkflowRun[];
  setActiveWorkflowRuns: (runs: ActiveWorkflowRun[]) => void;
}

const EMPTY: WorkflowStartForm = {
  workflow: null,
  repositoryId: null,
  where: NEW_WORKSPACE,
  chat: null,
  request: "",
  earlier: null,
  commands: {},
  madeWorkspaceId: null,
  starting: false,
  refused: null,
  error: null,
};

export const createWorkflowStartSlice: StateCreator<AppState, [], [], WorkflowStartSlice> = (
  set,
  get,
) => {
  /** Typed text counts as unsaved changes for the quit prompt. */
  const reportUnsaved = () => {
    const { workflowStart, workflowComments, setEditorUnsaved } = get();
    setEditorUnsaved("workflow-start", !!workflowStart?.request.trim());
    setEditorUnsaved(
      "workflow-answer",
      Object.values(workflowComments).some((c) => !c.closed && c.text.trim() !== ""),
    );
  };
  return {
    workflowStart: null,
    setUpWorkflowStart: (opening) => {
      set((s) => {
        const before = s.workflowStart;
        // A start on its way keeps the form it was made from.
        if (before?.starting) return s;
        const old = before?.request.trim() ? before.request : "";
        const request = opening.request?.trim() ? opening.request : old;
        const earlier = [before?.earlier, old === request ? "" : old]
          .filter((text, i, all) => !!text && all.indexOf(text) === i)
          .join("\n");
        // A workspace made for a start that did not happen is used again.
        const made = before?.madeWorkspaceId;
        const reuse =
          !!made &&
          opening.repositoryId === before?.repositoryId &&
          (opening.where ?? NEW_WORKSPACE) === NEW_WORKSPACE &&
          s.workspaces.some((w) => w.id === made && w.status === "Active");
        const kept = reuse
          ? { where: made, chat: before.chat, madeWorkspaceId: made }
          : {};
        return {
          workflowStart: { ...EMPTY, ...opening, ...kept, request, earlier: earlier || null },
        };
      });
      reportUnsaved();
    },
    updateWorkflowStart: (changes) => {
      set((s) => (s.workflowStart ? { workflowStart: { ...s.workflowStart, ...changes } } : s));
      reportUnsaved();
    },
    discardWorkflowStart: () => {
      set({ workflowStart: null });
      reportUnsaved();
    },
    workflowComments: {},
    setWorkflowComment: (actionId, runId, comment) => {
      set((s) => {
        const next = { ...s.workflowComments };
        if (comment === null) delete next[actionId];
        else next[actionId] = { runId, text: comment };
        return { workflowComments: next };
      });
      reportUnsaved();
    },
    keepWorkflowComment: (runId, open) => {
      set((s) => ({
        workflowComments: Object.fromEntries(
          Object.entries(s.workflowComments).map(([actionId, comment]) => [
            actionId,
            comment.runId === runId && actionId !== open ? { ...comment, closed: true } : comment,
          ]),
        ),
      }));
      reportUnsaved();
    },
    activeWorkflowRuns: [],
    // A run that ended, or went back to work, has no question left.
    setActiveWorkflowRuns: (runs) => {
      set({ activeWorkflowRuns: runs });
      const asking = new Set(runs.filter((r) => r.status === "needs_owner").map((r) => r.id));
      for (const { runId, closed } of Object.values(get().workflowComments)) {
        if (!closed && !asking.has(runId)) get().keepWorkflowComment(runId, null);
      }
    },
  };
};
