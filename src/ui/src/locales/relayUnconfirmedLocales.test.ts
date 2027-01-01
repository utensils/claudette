import { describe, expect, it } from "vitest";
import en from "./en/settings.json";

const files = import.meta.glob<Record<string, unknown>>("./*/settings.json", {
  eager: true,
  import: "default",
});
const isKey = (key: string) =>
  key.startsWith("relay_unconfirmed_") ||
  ["relay_error_team_unconfirmed", "relay_error_team_not_waiting"].includes(key);
const placeholders = (text: unknown) => (String(text).match(/\{\{\w+\}\}/g) ?? []).sort();

describe("teams to confirm", () => {
  it("has its strings in every language", () => {
    const base: Record<string, unknown> = en;
    const keys = Object.keys(base).filter(isKey).sort();
    expect(keys).toHaveLength(16);
    expect(Object.keys(files)).toHaveLength(7);
    for (const [file, dict] of Object.entries(files)) {
      expect(Object.keys(dict).filter(isKey).sort(), file).toEqual(keys);
      for (const key of keys) {
        expect(placeholders(dict[key]), `${file} ${key}`).toEqual(placeholders(base[key]));
      }
    }
  });
});
