// The core's verdict on the definition being edited. It is the only judge: a
// verdict counts only for the very definition it was given for.
import { useEffect, useRef, useState } from "react";
import { validateWorkflowDefinition } from "../../../services/tauri";
import { factoryErrorMessage } from "../../../utils/factoryError";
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
  const message = factoryErrorMessage(failure);
  const fails = (steps: WorkflowDefinition["steps"]) =>
    validateWorkflowDefinition({ ...definition, steps }).then(
      () => false,
      (error: unknown) => String(error) === String(failure),
    );
  // Failing with no step at all says the trouble is not in one.
  const whole = [{ code: "malformed", message }];
  if (await fails({})) return whole;
  const probes = await Promise.all(
    Object.entries(definition.steps).map(async ([id, step]) =>
      (await fails(Object.fromEntries([[id, step]]))) ? id : null,
    ),
  );
  const steps = probes.filter((id) => id !== null);
  return steps.length > 0 ? steps.map((step) => ({ code: "malformed", step, message })) : whole;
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
