import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const LOCALES = readdirSync(__dirname, { withFileTypes: true })
  .filter((d) => d.isDirectory())
  .map((d) => d.name);

describe("agent_status_* labels", () => {
  it.each(LOCALES)("%s has a distinct label for every state", (locale) => {
    const common = JSON.parse(readFileSync(join(__dirname, locale, "common.json"), "utf8")) as Record<string, string>;
    const labels = Object.entries(common).filter(([k]) => k.startsWith("agent_status_"));
    expect(labels.map(([k]) => k)).toContain("agent_status_waiting");
    expect(new Set(labels.map(([, v]) => v)).size).toBe(labels.length);
  });
});
