import { describe, expect, it } from "vitest";

import { visibleUsageProviders } from "./usageProviders";

const codex = { kind: "codex_native" as const, enabled: true };
const agy = { kind: "antigravity" as const, enabled: true };
const anthropic = { kind: "anthropic" as const, enabled: true };

// Arguments: backends, codexEnabled, antigravityEnabled.
describe("visibleUsageProviders", () => {
  it("always lists Claude", () => {
    expect(visibleUsageProviders([anthropic], false, false)).toEqual(["claude"]);
  });

  it("lists Codex only when the Codex gate is on and a backend is enabled", () => {
    expect(visibleUsageProviders([anthropic, codex], false, false)).toEqual([
      "claude",
    ]);
    expect(visibleUsageProviders([anthropic, codex], false, true)).toEqual([
      "claude",
    ]);
    expect(visibleUsageProviders([anthropic, codex], true, false)).toEqual([
      "claude",
      "codex",
    ]);
    expect(
      visibleUsageProviders([{ ...codex, enabled: false }], true, true),
    ).toEqual(["claude"]);
  });

  it("lists Antigravity only when the Antigravity gate is on and it is enabled", () => {
    expect(visibleUsageProviders([agy], true, false)).toEqual(["claude"]);
    expect(visibleUsageProviders([agy], false, true)).toEqual([
      "claude",
      "antigravity",
    ]);
    expect(
      visibleUsageProviders([{ ...agy, enabled: false }], false, true),
    ).toEqual(["claude"]);
  });

  it("keeps display order Claude, Codex, Antigravity", () => {
    expect(visibleUsageProviders([agy, codex, anthropic], true, true)).toEqual([
      "claude",
      "codex",
      "antigravity",
    ]);
  });
});
