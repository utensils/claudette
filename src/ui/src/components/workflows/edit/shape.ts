// Whether parsed JSON has the types `format.rs` gives each field. The editor
// draws and changes only a definition that does; whether it is valid is the
// core's call. A field the format does not have is left to the core too.

type Obj = Record<string, unknown>;
type Check = (v: unknown) => boolean;

export const isObject = (v: unknown): v is Obj => typeof v === "object" && v !== null && !Array.isArray(v);
const text: Check = (v) => typeof v === "string";
const number: Check = (v) => typeof v === "number";
const flag: Check = (v) => typeof v === "boolean";
const texts: Check = (v) => Array.isArray(v) && v.every(text);
const textMap: Check = (v) => isObject(v) && Object.values(v).every(text);
/** May be left out, or written as `null`. */
const maybe =
  (is: Check): Check =>
  (v) =>
    v === undefined || v === null || is(v);
/** May be left out, but `null` is not one of its values. */
const or =
  (is: Check): Check =>
  (v) =>
    v === undefined || is(v);

const EVERY_STEP = { type: text, title: maybe(text), stage: or(text) };
const APPROVAL = { needs_approval: or(flag), on: or(textMap) };
const STEP_FIELDS: Record<string, Record<string, Check>> = {
  agents: {
    use: or(texts),
    choose: maybe(text),
    access: or(text),
    report: maybe(text),
    wait: or(text),
    combine: maybe(text),
    session: maybe(text),
    max_rounds: maybe(number),
    exhausted: maybe(text),
    on: or(textMap),
  },
  gate: { requires: maybe(texts), on: or(textMap) },
  command: { ...APPROVAL, run: texts, timeout_minutes: maybe(number) },
  scm: { ...APPROVAL, action: text },
  end: {},
};

function badKey(value: Obj, fields: Record<string, Check>): string | null {
  return Object.keys(fields).find((key) => !fields[key](value[key])) ?? null;
}

/** The path of the first field with the wrong type; empty for the whole of it. */
export function shapeFault(value: unknown): string[] | null {
  if (!isObject(value)) return [];
  const top = badKey(value, {
    version: or(number),
    id: text,
    title: maybe(text),
    description: maybe(text),
    start: or(text),
    defaults: or(isObject),
    steps: isObject,
  });
  if (top) return [top];
  const failed = (value.defaults as Obj | undefined)?.failed;
  if (failed !== undefined) {
    if (!isObject(failed)) return ["defaults", "failed"];
    const bad = badKey(failed, { retry: or(number), then: or(text) });
    if (bad) return ["defaults", "failed", bad];
  }
  for (const [id, step] of Object.entries(value.steps as Obj)) {
    if (!isObject(step)) return ["steps", id];
    const type = step.type;
    const known = typeof type === "string" && Object.hasOwn(STEP_FIELDS, type) ? STEP_FIELDS[type] : {};
    const bad = badKey(step, { ...EVERY_STEP, ...known });
    if (bad) return ["steps", id, bad];
  }
  return null;
}
