// The core's verdict on the definition being edited. It is the only judge: a
// verdict counts only for the very definition it was given for.
import { useEffect, useRef, useState } from "react";
import { validateWorkflowDefinition } from "../../../services/tauri";
import type { WorkflowDefinition, WorkflowDefinitionError } from "../../../types/workflowDefinitions";

export const VALIDATE_DELAY_MS = 180;

export interface Verdict {
  definition: WorkflowDefinition;
  issues: WorkflowDefinitionError[];
}

/**
 * The core could not read `definition` at all, and its message names no place.
 * Ask about one step at a time to find the steps it cannot read.
 */
async function unreadable(definition: WorkflowDefinition, failure: unknown): Promise<WorkflowDefinitionError[]> {
  const message = failure instanceof Error ? failure.message : String(failure);
  const probes = await Promise.all(
    Object.entries(definition.steps).map(([id, step]) =>
      validateWorkflowDefinition({ ...definition, steps: Object.fromEntries([[id, step]]) }).then(
        () => null,
        (error: unknown) => (String(error) === String(failure) ? id : null),
      ),
    ),
  );
  const steps = probes.filter((id) => id !== null);
  // All of them failing alike says the trouble is not in any one step.
  const named = steps.length > 0 && (steps.length === 1 || steps.length < probes.length);
  return named
    ? steps.map((step) => ({ code: "malformed", step, message }))
    : [{ code: "malformed", message }];
}

export function useValidation(definition: WorkflowDefinition) {
  const [verdict, setVerdict] = useState<Verdict | null>(null);
  // Only the newest question may be answered.
  const latest = useRef(0);

  useEffect(() => {
    const mine = ++latest.current;
    const timer = window.setTimeout(() => {
      void validateWorkflowDefinition(definition)
        .catch((failure: unknown) => unreadable(definition, failure))
        .then((issues) => {
          if (latest.current === mine) setVerdict({ definition, issues });
        });
    }, VALIDATE_DELAY_MS);
    return () => {
      latest.current += 1;
      window.clearTimeout(timer);
    };
  }, [definition]);

  return {
    /** The last answer, which may be about an earlier version. */
    issues: verdict?.issues ?? [],
    /** Whether that answer is about this version. */
    current: verdict?.definition === definition,
  };
}
