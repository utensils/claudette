/**
 * Small validation helpers for the rich block parsers. Each check throws a
 * `SpecError` whose message names the field path, e.g.
 * `series[0].values[3] is "n/a", expected a number`. The parsers catch it
 * once at the top and turn it into a `{ ok: false, error }` result.
 */
export class SpecError extends Error {
  /** JSON path of the failing value in `join` notation; "" is the root. */
  readonly field: string;
  constructor(message: string, field = "") {
    super(message);
    this.field = field;
  }
}

export type Obj = Record<string, unknown>;

export function describeValue(value: unknown): string {
  if (value === undefined) return "missing";
  if (value === null) return "null";
  if (Array.isArray(value)) return "a list";
  if (typeof value === "object") return "an object";
  if (typeof value === "string") {
    const shown = value.length > 40 ? `${value.slice(0, 40)}…` : value;
    return JSON.stringify(shown);
  }
  return String(value);
}

export function fail(path: string, value: unknown, expected: string, field = path): never {
  const what = value === undefined ? "is missing" : `is ${describeValue(value)}`;
  throw new SpecError(`${path} ${what}, expected ${expected}`, field);
}

export function join(path: string, key: string | number): string {
  if (typeof key === "number") return `${path}[${key}]`;
  return path ? `${path}.${key}` : key;
}

export function isObj(value: unknown): value is Obj {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function obj(value: unknown, path: string): Obj {
  if (!isObj(value)) fail(path || "the block", value, "an object", path);
  return value;
}

export function list(value: unknown, path: string, min: number, max: number): unknown[] {
  if (!Array.isArray(value)) fail(path, value, "a list");
  if (value.length < min) {
    throw new SpecError(`${path} has ${value.length} entries, expected at least ${min}`, path);
  }
  if (value.length > max) {
    throw new SpecError(`${path} has ${value.length} entries, the most is ${max}`, path);
  }
  return value;
}

export function str(value: unknown, path: string): string {
  if (typeof value !== "string" || value.trim() === "") fail(path, value, "text");
  return value;
}

export function optStr(value: unknown, path: string): string | undefined {
  if (value === undefined || value === null) return undefined;
  return str(value, path);
}

/** Text or a number, kept as display text (metric values, x labels). */
export function label(value: unknown, path: string): string {
  if (typeof value === "number" && Number.isFinite(value)) return String(value);
  if (typeof value === "string") return value;
  return fail(path, value, "text or a number");
}

export function num(value: unknown, path: string): number {
  if (typeof value !== "number" || !Number.isFinite(value)) fail(path, value, "a number");
  return value;
}

export function optBool(value: unknown, path: string): boolean | undefined {
  if (value === undefined || value === null) return undefined;
  if (typeof value !== "boolean") fail(path, value, "true or false");
  return value;
}

export function oneOf<T extends string>(
  value: unknown,
  path: string,
  allowed: readonly T[],
): T {
  if (typeof value !== "string" || !(allowed as readonly string[]).includes(value)) {
    fail(path, value, `one of ${allowed.map((a) => `"${a}"`).join(", ")}`);
  }
  return value as T;
}

export function optOneOf<T extends string>(
  value: unknown,
  path: string,
  allowed: readonly T[],
): T | undefined {
  if (value === undefined || value === null) return undefined;
  return oneOf(value, path, allowed);
}

export function numbers(value: unknown, path: string, min: number, max: number): number[] {
  return list(value, path, min, max).map((v, i) => num(v, join(path, i)));
}

/** Text with a length cap. Lengths count UTF-16 units (`String.length`). */
export function strMax(value: unknown, path: string, max: number): string {
  const text = str(value, path);
  if (text.length > max) {
    throw new SpecError(`${path} is ${text.length} characters, the most is ${max}`, path);
  }
  return text;
}

export function optStrMax(value: unknown, path: string, max: number): string | undefined {
  if (value === undefined || value === null) return undefined;
  return strMax(value, path, max);
}

/** A string that may be empty (table-like cells). */
export function anyStr(value: unknown, path: string): string {
  if (typeof value !== "string") fail(path, value, "text");
  return value;
}

/** A whole number in `[min, max]`; `1.0` counts as 1. */
export function int(value: unknown, path: string, min: number, max = Number.MAX_SAFE_INTEGER): number {
  if (typeof value !== "number" || !Number.isInteger(value)) fail(path, value, "a whole number");
  if (value < min || value > max) {
    const range = max === Number.MAX_SAFE_INTEGER ? `at least ${min}` : `between ${min} and ${max}`;
    throw new SpecError(`${path} is ${value}, expected ${range}`, path);
  }
  return value;
}

export function optInt(value: unknown, path: string, min: number, max?: number): number | undefined {
  if (value === undefined || value === null) return undefined;
  return int(value, path, min, max);
}

/** A number in `[min, max]`. */
export function numRange(value: unknown, path: string, min: number, max: number): number {
  const n = num(value, path);
  if (n < min || n > max) throw new SpecError(`${path} is ${n}, expected between ${min} and ${max}`, path);
  return n;
}

/** Exactly two strings (labels, alt text). */
export function stringPair(value: unknown, path: string): [string, string] {
  const items = list(value, path, 2, 2);
  return [str(items[0], join(path, 0)), str(items[1], join(path, 1))];
}
