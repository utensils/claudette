// What the start form reads: the repository's workflows, and what speaks
// against starting the one picked.
import { useEffect, useRef, useState } from "react";
import { listWorkflowDefinitions } from "../../../services/tauri/workflowDefinitions";
import type { WorkflowStartForm } from "../../../stores/slices/workflowStartSlice";
import type { ListedWorkflow } from "../../../types/workflowDefinitions";
import type { WorkflowCheckCommand, WorkflowPreflight } from "../../../types/workflowRuns";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { checkStart } from "./startRun";

export function useWorkflowChoices(repositoryId: string | null, reload: number) {
  const [read, setRead] = useState<{
    repositoryId: string | null;
    workflows: ListedWorkflow[];
    error: string | null;
  } | null>(null);
  useEffect(() => {
    let cancelled = false;
    listWorkflowDefinitions(repositoryId).then(
      (list) => !cancelled && setRead({ repositoryId, workflows: list.workflows, error: null }),
      (err) =>
        !cancelled &&
        setRead({ repositoryId, workflows: [], error: factoryErrorMessage(err) }),
    );
    return () => {
      cancelled = true;
    };
  }, [repositoryId, reload]);
  return read?.repositoryId === repositoryId ? read : null;
}

export interface Check {
  /** Null while it is not known. */
  found: WorkflowPreflight | null;
  /** The commands that can be replaced, kept while the same workflow and
   *  place are checked again, so that a field being typed in stays. */
  commands: WorkflowCheckCommand[];
  error: string | null;
  checking: boolean;
}

/** How long a command has to be left alone before it is checked. */
export const COMMAND_CHECK_WAIT_MS = 300;

/** Asks again when something that decides the answer changes, never for a
 *  letter typed into the request. */
export function useStartCheck(
  form: WorkflowStartForm | null,
  listed: ListedWorkflow | undefined,
  again: number,
): Check {
  const place =
    form && listed
      ? JSON.stringify([listed.source, listed.id, listed.shown_revision, form.where, form.repositoryId])
      : null;
  const typed = form ? JSON.stringify(form.commands) : "";
  const key =
    form && place !== null && !form.starting
      ? JSON.stringify([place, form.chat?.sessionId ?? null, typed, again])
      : null;
  const [read, setRead] = useState<(Check & { key: string; place: string }) | null>(null);
  const asked = useRef({ place, typed, again });
  useEffect(() => {
    if (key === null || place === null || !form || !listed) return;
    let cancelled = false;
    // "Check again" is a press, not typing, and does not wait.
    const typing =
      asked.current.place === place && asked.current.again === again && asked.current.typed !== typed;
    const ask = () => {
      asked.current = { place, typed, again };
      const settle = (found: WorkflowPreflight | null, error: string | null) =>
        !cancelled &&
        setRead((before) => ({
          key,
          place,
          found,
          commands: found?.check_commands ?? (before?.place === place ? before.commands : []),
          error,
          checking: false,
        }));
      checkStart(form, listed).then(
        (found) => settle(found, null),
        (err) => settle(null, factoryErrorMessage(err)),
      );
    };
    const timer = typing ? setTimeout(ask, COMMAND_CHECK_WAIT_MS) : null;
    if (!typing) ask();
    return () => {
      cancelled = true;
      if (timer !== null) clearTimeout(timer);
    };
    // `key` holds everything of `form` and `listed` that the answer depends on.
  }, [key]); // eslint-disable-line react-hooks/exhaustive-deps
  if (read && read.key === key) return read;
  const commands = read?.place === place ? read.commands : [];
  return { found: null, commands, error: null, checking: key !== null };
}
