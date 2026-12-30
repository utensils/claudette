// Reading what was typed in the JSON view.
import type { WorkflowDefinition } from "../../../types/workflowDefinitions";

/** Where typed JSON went wrong: its syntax, or a shape the editor cannot hold. */
export type JsonProblem =
  | { kind: "syntax"; detail: string; line: number | null }
  | { kind: "shape"; step: string | null; line: number | null };

export type JsonRead = { definition: WorkflowDefinition } | { problem: JsonProblem };

type Obj = Record<string, unknown>;
const isObject = (v: unknown): v is Obj => typeof v === "object" && v !== null && !Array.isArray(v);
const optional = (v: unknown, is: (v: unknown) => boolean) => v === undefined || v === null || is(v);
const isText = (v: unknown) => typeof v === "string";
const isTexts = (v: unknown) => Array.isArray(v) && v.every(isText);
const isOutcomes = (v: unknown) => isObject(v) && Object.values(v).every(isText);

/** Whether the editor can hold a step. Whether it is valid is the core's call. */
function fitsStep(step: unknown): boolean {
  return (
    isObject(step) &&
    isText(step.type) &&
    optional(step.title, isText) &&
    (step.on === undefined || isOutcomes(step.on)) &&
    (step.use === undefined || isTexts(step.use)) &&
    (step.run === undefined ? step.type !== "command" : isTexts(step.run)) &&
    optional(step.requires, isTexts) &&
    optional(step.choose, isText) &&
    optional(step.action, isText)
  );
}

/** The line a step is written on: its key among the keys of `steps`, not the
 *  same word elsewhere, such as a result of an earlier step. */
export function lineOfStep(text: string, step: string): number | null {
  // Strings, then brackets; what is between them does not matter here.
  const tokens = /"(?:[^"\\]|\\.)*"|[{}[\]]/g;
  const isKey = /\s*:/y;
  let depth = 0;
  let inSteps = false;
  for (let match = tokens.exec(text); match; match = tokens.exec(text)) {
    const token = match[0];
    if (token === "{" || token === "[") depth += 1;
    else if (token === "}" || token === "]") depth -= 1;
    else {
      isKey.lastIndex = tokens.lastIndex;
      if (!isKey.test(text)) continue;
      if (depth === 1) inSteps = JSON.parse(token) === "steps";
      else if (depth === 2 && inSteps && JSON.parse(token) === step) {
        return text.slice(0, match.index).split("\n").length;
      }
    }
  }
  return null;
}

/** The line a parser's message points at, when it does. */
function lineOfError(text: string, message: string): number | null {
  const line = /line (\d+)/.exec(message);
  if (line) return Number(line[1]);
  const position = /position (\d+)/.exec(message);
  return position ? text.slice(0, Number(position[1])).split("\n").length : null;
}

export function readJson(text: string): JsonRead {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error);
    return { problem: { kind: "syntax", detail, line: lineOfError(text, detail) } };
  }
  const whole: JsonRead = { problem: { kind: "shape", step: null, line: null } };
  if (!isObject(value) || !isObject(value.steps) || !isText(value.id)) return whole;
  if (!optional(value.title, isText) || !optional(value.description, isText)) return whole;
  if (value.defaults !== undefined && !isObject(value.defaults)) return whole;
  for (const [id, step] of Object.entries(value.steps)) {
    if (!fitsStep(step)) return { problem: { kind: "shape", step: id, line: lineOfStep(text, id) } };
  }
  return { definition: value as unknown as WorkflowDefinition };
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
