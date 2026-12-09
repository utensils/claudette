// Small readers for values that crossed the transport as `unknown`. Each
// returns a fallback instead of throwing, so a missing optional field or
// a field of an unexpected type never breaks a screen. Unknown fields are
// never read, so they are ignored.

export type Json = Record<string, unknown>;

export function asRecord(value: unknown): Json | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Json)
    : null;
}

export function str(obj: Json, key: string): string | null {
  const v = obj[key];
  return typeof v === "string" ? v : null;
}

export function num(obj: Json, key: string): number | null {
  const v = obj[key];
  return typeof v === "number" && Number.isFinite(v) ? v : null;
}

export function bool(obj: Json, key: string): boolean | null {
  const v = obj[key];
  return typeof v === "boolean" ? v : null;
}

export function arr(obj: Json, key: string): unknown[] {
  const v = obj[key];
  return Array.isArray(v) ? v : [];
}

export function strings(value: unknown): string[] {
  return Array.isArray(value)
    ? value.filter((v): v is string => typeof v === "string")
    : [];
}
