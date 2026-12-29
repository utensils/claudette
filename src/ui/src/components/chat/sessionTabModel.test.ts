import { describe, expect, it } from "vitest";
import { buildModelRegistry } from "./modelRegistry";
import { sessionTabModelLabel } from "./sessionTabModel";

const registry = buildModelRegistry(false, [], false);

describe("sessionTabModelLabel", () => {
  it("returns the registry label for the session's model", () => {
    expect(sessionTabModelLabel(registry, "opus", "anthropic")).toBe("Opus 5.6");
    expect(sessionTabModelLabel(registry, "sonnet", undefined)).toBe("Sonnet 5.6");
  });

  it("returns null until a model is selected or when the registry lacks it", () => {
    expect(sessionTabModelLabel(registry, undefined, undefined)).toBeNull();
    expect(sessionTabModelLabel(registry, "no-such-model", "anthropic")).toBeNull();
  });
});
