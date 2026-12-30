// Reading what was typed in the JSON view.
import type { WorkflowDefinition } from "../../../types/workflowDefinitions";
import { lineAt, lineOfPath, syntaxErrorAt } from "./jsonText";
import { isObject, shapeFault } from "./shape";

/** Where typed JSON went wrong: its syntax, or a type the editor cannot hold.
 *  A shape fault names its step, or else the field outside any step. */
export type JsonProblem =
  | { kind: "syntax"; detail: string; line: number | null }
  | { kind: "shape"; step: string | null; field: string | null; line: number | null };

export type JsonRead = { definition: WorkflowDefinition } | { problem: JsonProblem };

export function readJson(text: string): JsonRead {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error);
    const at = syntaxErrorAt(text);
    return { problem: { kind: "syntax", detail, line: at === null ? null : lineAt(text, at) } };
  }
  const path = shapeFault(value);
  if (!path) return { definition: value as WorkflowDefinition };
  const step = path[0] === "steps" && path.length > 1 ? path[1] : null;
  const field = step === null && path.length > 0 ? path.join(".") : null;
  // A field that is missing has no line: what should hold it does.
  let line: number | null = null;
  for (let length = path.length; line === null && length > 0; length -= 1) {
    line = lineOfPath(text, path.slice(0, length));
  }
  return { problem: { kind: "shape", step, field, line } };
}

/** Whether two definitions say the same, whatever order their keys are in. */
export function sameJson(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (Array.isArray(a)) return Array.isArray(b) && a.length === b.length && a.every((v, i) => sameJson(v, b[i]));
  if (!isObject(a) || !isObject(b)) return false;
  const keys = Object.keys(a);
  return (
    keys.length === Object.keys(b).length && keys.every((k) => Object.hasOwn(b, k) && sameJson(a[k], b[k]))
  );
}
