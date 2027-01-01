import { useCallback, useEffect, useRef, useState } from "react";
import { getWorkflowRun, onWorkflowRunUpdated } from "../../../services/tauri/workflowRuns";
import type { WorkflowRunDetail } from "../../../types/workflowRuns";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { RUN_READ_RETRY_MS } from "../../chat/bots/workflowRunsLoader";

/** A damaged run can come without the lists: the page still reads. */
function whole(run: WorkflowRunDetail): WorkflowRunDetail {
  return {
    ...run,
    agents: run.agents ?? [],
    answers: run.answers ?? [],
    steps: run.steps ?? [],
    history: run.history ?? [],
  };
}

export interface RunState {
  run: WorkflowRunDetail | null;
  /** Why the run could not be read. What was read before stays. */
  error: string | null;
  /** Changes to the run are not being heard: what shows can be old. `reload`
   *  tries again. */
  deaf: boolean;
  /** Take a run a command just returned. */
  apply: (run: WorkflowRunDetail) => void;
  reload: () => void;
}

/** One run, read again whenever it changes. Mount per run. */
export function useRun(runId: string): RunState {
  const [run, setRun] = useState<WorkflowRunDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [deaf, setDeaf] = useState(false);
  const [listens, setListens] = useState(0);
  // Reads overlap; only the answer asked for last counts.
  const asked = useRef(0);
  const alive = useRef(true);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);

  const read = useCallback(
    async function read(attempt: number) {
      const request = ++asked.current;
      clearTimeout(timer.current);
      const current = () => alive.current && request === asked.current;
      try {
        const next = await getWorkflowRun(runId);
        if (!current()) return;
        setRun(whole(next));
        setError(null);
      } catch (err) {
        if (!current()) return;
        setError(factoryErrorMessage(err));
        const wait = RUN_READ_RETRY_MS[attempt];
        if (wait !== undefined) timer.current = setTimeout(() => void read(attempt + 1), wait);
      }
    },
    [runId],
  );

  useEffect(() => {
    alive.current = true;
    // Listen before reading, so no change falls between the two.
    const listening = Promise.resolve()
      .then(() =>
        onWorkflowRunUpdated((update) => {
          if (update.run_id === runId) void read(0);
        }),
      )
      .then((stop) => {
        if (alive.current) setDeaf(false);
        return stop;
      })
      .catch((err: unknown) => {
        if (alive.current) setDeaf(true);
        console.warn("Could not listen for the run:", err);
        return () => {};
      });
    void listening.then(() => {
      if (alive.current) void read(0);
    });
    return () => {
      alive.current = false;
      clearTimeout(timer.current);
      void listening.then((stop) => stop());
    };
  }, [runId, read, listens]);

  const apply = useCallback(
    (next: WorkflowRunDetail) => {
      setRun(whole(next));
      setError(null);
      // What the command returned can already be old: read once more, which
      // also drops the reads asked for before it.
      void read(0);
    },
    [read],
  );
  const reload = useCallback(() => {
    if (deaf) setListens((n) => n + 1);
    else void read(0);
  }, [deaf, read]);
  return { run, error, deaf, apply, reload };
}
