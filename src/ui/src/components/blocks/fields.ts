/**
 * Small validation helpers for the rich block parsers. Each check throws a
 * `SpecError` whose message names the field path, e.g.
 * `series[0].values[3] is "n/a", expected a number`. The parsers catch it
 * once at the top and turn it into a `{ ok: false, error }` result.
 */
export class SpecError extends Error {}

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

export function fail(path: string, value: unknown, expected: string): never {
  const what = value === undefined ? "is missing" : `is ${describeValue(value)}`;
  throw new SpecError(`${path} ${what}, expected ${expected}`);
}

export function join(path: string, key: string | number): string {
  if (typeof key === "number") return `${path}[${key}]`;
  return path ? `${path}.${key}` : key;
}

export function isObj(value: unknown): value is Obj {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function obj(value: unknown, path: string): Obj {
  if (!isObj(value)) fail(path || "the block", value, "an object");
  return value;
}

export function list(value: unknown, path: string, min: number, max: number): unknown[] {
  if (!Array.isArray(value)) fail(path, value, "a list");
  if (value.length < min) {
    throw new SpecError(`${path} has ${value.length} entries, expected at least ${min}`);
  }
  if (value.length > max) {
    throw new SpecError(`${path} has ${value.length} entries, the most is ${max}`);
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
