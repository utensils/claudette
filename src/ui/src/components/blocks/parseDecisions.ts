/**
 * Parsers for the decision-oriented blocks: callout, choice, decision, plan,
 * compare, annotate and code. Each throws `SpecError` (with the failing
 * field) on the first fault; `parseRichBlock` turns that into a result.
 */
import {
  SpecError,
  fail,
  int,
  isObj,
  join,
  list,
  numRange,
  obj,
  oneOf,
  optBool,
  optOneOf,
  optStr,
  optStrMax,
  str,
  strMax,
  stringPair,
} from "./fields";
import { sourcePathProblem } from "./sourcePath";
import {
  WEEKDAYS,
  type AnnotateSpec,
  type CalloutSpec,
  type ChoiceSpec,
  type CodeSpec,
  type CompareSpec,
  type DecisionSpec,
  type PlanSpec,
  type Weekday,
} from "./types";

/** Size caps for the new blocks; exceeding one names the field. */
export const BLOCK_LIMITS = {
  calloutText: 400,
  calloutBy: 40,
  choiceCriteria: 8,
  choiceOptionsMin: 2,
  choiceOptionsMax: 4,
  optionId: 8,
  rejected: 6,
  supersedes: 64,
  planSteps: 12,
  planDays: 14,
  planWeeks: 12,
  annotatePins: 12,
  codeLines: 200,
  hexMin: 7,
  hexMax: 40,
} as const;

/** True when `data` is a JSON object holding a non-null `key` (D16). */
export function isBlockObject(data: unknown, key: string): boolean {
  return isObj(data) && data[key] !== undefined && data[key] !== null;
}

export function parseCallout(data: unknown): CalloutSpec {
  const o = obj(data, "");
  return {
    kind: "callout",
    level: oneOf(o.kind, "kind", ["ask", "risk", "note", "caveat"] as const),
    text: strMax(o.text, "text", BLOCK_LIMITS.calloutText),
    by: optStrMax(o.by, "by", BLOCK_LIMITS.calloutBy),
  };
}

export function parseChoice(data: unknown): ChoiceSpec {
  const o = obj(data, "");
  const caption = str(o.caption, "caption");
  const criteria = list(o.criteria, "criteria", 1, BLOCK_LIMITS.choiceCriteria).map((c, i) =>
    str(c, join("criteria", i)),
  );
  const ids = new Set<string>();
  let recommended = false;
  const options = list(o.options, "options", BLOCK_LIMITS.choiceOptionsMin, BLOCK_LIMITS.choiceOptionsMax).map(
    (raw, i) => {
      const p = join("options", i);
      const opt = obj(raw, p);
      const id = strMax(opt.id, join(p, "id"), BLOCK_LIMITS.optionId);
      if (ids.has(id)) throw new SpecError(`${join(p, "id")} "${id}" is used twice`, join(p, "id"));
      ids.add(id);
      const name = str(opt.name, join(p, "name"));
      const cellsPath = join(p, "cells");
      const cells = list(opt.cells, cellsPath, 0, Number.MAX_SAFE_INTEGER).map((c, ci) =>
        str(c, join(cellsPath, ci)),
      );
      if (cells.length !== criteria.length) {
        throw new SpecError(
          `${cellsPath} has ${cells.length} entries, expected ${criteria.length} (one per criterion)`,
          cellsPath,
        );
      }
      const isRec = optBool(opt.recommended, join(p, "recommended")) ?? false;
      if (isRec && recommended) {
        throw new SpecError(`${join(p, "recommended")} is set twice, at most one option is recommended`, join(p, "recommended"));
      }
      recommended ||= isRec;
      return { id, name, cells, recommended: isRec };
    },
  );
  return { kind: "choice", caption, criteria, options };
}

export function parseDecision(data: unknown): DecisionSpec {
  const o = obj(data, "");
  const decided = str(o.decided, "decided");
  const because = str(o.because, "because");
  const rejected =
    o.rejected === undefined || o.rejected === null
      ? []
      : list(o.rejected, "rejected", 0, BLOCK_LIMITS.rejected).map((r, i) => str(r, join("rejected", i)));
  return {
    kind: "decision",
    decided,
    because,
    rejected,
    revisitIf: optStr(o.revisit_if, "revisit_if"),
    supersedes: optStrMax(o.supersedes, "supersedes", BLOCK_LIMITS.supersedes),
  };
}

export function parsePlan(data: unknown): PlanSpec {
  const o = obj(data, "");
  const caption = str(o.caption, "caption");
  const unit = oneOf(o.unit, "unit", ["day", "week"] as const);
  const lengthKey = unit === "day" ? "days" : "weeks";
  const otherKey = unit === "day" ? "weeks" : "days";
  let visible = false;
  const steps = list(o.steps, "steps", 1, BLOCK_LIMITS.planSteps).map((raw, i) => {
    const p = join("steps", i);
    const s = obj(raw, p);
    const name = str(s.name, join(p, "name"));
    const startPath = join(p, "start");
    let start: number | Weekday;
    if (typeof s.start === "string") {
      if (!(WEEKDAYS as readonly string[]).includes(s.start)) {
        fail(startPath, s.start, `a whole number or one of ${WEEKDAYS.map((d) => `"${d}"`).join(", ")}`);
      }
      if (unit !== "day") {
        throw new SpecError(`${startPath} is a weekday name, which only works with unit "day"`, startPath);
      }
      start = s.start as Weekday;
    } else {
      start = int(s.start, startPath, 0);
    }
    if (s[otherKey] !== undefined && s[otherKey] !== null) {
      throw new SpecError(`${join(p, otherKey)} does not apply to unit "${unit}", use ${lengthKey}`, join(p, otherKey));
    }
    const length = int(
      s[lengthKey],
      join(p, lengthKey),
      1,
      unit === "day" ? BLOCK_LIMITS.planDays : BLOCK_LIMITS.planWeeks,
    );
    const isVisible = optBool(s.visible, join(p, "visible")) ?? false;
    if (isVisible && visible) {
      throw new SpecError(`${join(p, "visible")} is set twice, at most one step is visible`, join(p, "visible"));
    }
    visible ||= isVisible;
    return { name, start, length, visible: isVisible };
  });
  return { kind: "plan", caption, unit, steps };
}

const IMAGE_EXT = /\.(?:png|jpe?g|gif|webp)$/i;

/** Whether a workspace path names one of the supported image types. */
export function isImagePath(path: string): boolean {
  return IMAGE_EXT.test(path.trim());
}

function workspacePath(value: unknown, path: string): string {
  const text = str(value, path).trim();
  const problem = sourcePathProblem(text);
  if (problem) throw new SpecError(`${path} ${problem}`, path);
  return text;
}

export function parseCompare(data: unknown): CompareSpec {
  const o = obj(data, "");
  const before = workspacePath(o.before, "before");
  const after = workspacePath(o.after, "after");
  if (isImagePath(before) !== isImagePath(after)) {
    throw new SpecError("after is a different kind of file from before, give two images or two text files", "after");
  }
  return {
    kind: "compare",
    before,
    after,
    media: isImagePath(before) ? "image" : "text",
    labels: o.labels === undefined || o.labels === null ? undefined : stringPair(o.labels, "labels"),
    alt: o.alt === undefined || o.alt === null ? undefined : stringPair(o.alt, "alt"),
    mode: optOneOf(o.mode, "mode", ["side", "slider"] as const) ?? "side",
  };
}

export function parseAnnotate(data: unknown): AnnotateSpec {
  const o = obj(data, "");
  const image = workspacePath(o.image, "image");
  const alt = optStr(o.alt, "alt");
  const pins = list(o.pins, "pins", 1, BLOCK_LIMITS.annotatePins).map((raw, i) => {
    const p = join("pins", i);
    const pin = obj(raw, p);
    return {
      x: numRange(pin.x, join(p, "x"), 0, 100),
      y: numRange(pin.y, join(p, "y"), 0, 100),
      text: str(pin.text, join(p, "text")),
    };
  });
  return { kind: "annotate", image, alt, pins };
}

function hex(value: unknown, path: string): string {
  const text = str(value, path);
  if (!/^[0-9a-fA-F]+$/.test(text) || text.length < BLOCK_LIMITS.hexMin || text.length > BLOCK_LIMITS.hexMax) {
    fail(path, value, `a commit hash of ${BLOCK_LIMITS.hexMin} to ${BLOCK_LIMITS.hexMax} hex digits`);
  }
  return text;
}

function lineRange(value: unknown, path: string): [number, number] {
  const pair = list(value, path, 2, 2);
  const from = int(pair[0], join(path, 0), 1);
  const to = int(pair[1], join(path, 1), 1);
  if (from > to) throw new SpecError(`${join(path, 1)} is ${to}, before the start ${from}`, join(path, 1));
  return [from, to];
}

export function parseCode(data: unknown): CodeSpec {
  const o = obj(data, "");
  const path = workspacePath(o.path, "path");
  const commit = o.commit === undefined || o.commit === null ? undefined : hex(o.commit, "commit");
  const [from, to] = lineRange(o.lines, "lines");
  if (to - from + 1 > BLOCK_LIMITS.codeLines) {
    throw new SpecError(`lines spans ${to - from + 1} lines, the most is ${BLOCK_LIMITS.codeLines}`, "lines[1]");
  }
  let highlight: CodeSpec["highlight"];
  if (o.highlight !== undefined && o.highlight !== null) {
    const [hf, ht] = lineRange(o.highlight, "highlight");
    if (hf < from) throw new SpecError(`highlight[0] is ${hf}, outside lines ${from} to ${to}`, "highlight[0]");
    if (ht > to) throw new SpecError(`highlight[1] is ${ht}, outside lines ${from} to ${to}`, "highlight[1]");
    highlight = { from: hf, to: ht };
  }
  let diffFrom: string | undefined;
  if (o.diff !== undefined && o.diff !== null) {
    diffFrom = hex(obj(o.diff, "diff").from, "diff.from");
  }
  return { kind: "code", path, commit, from, to, highlight, diffFrom };
}
