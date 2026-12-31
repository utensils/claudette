import { describe, it, expect } from "vitest";
import { isFastSupported, isEffortSupported, isXhighEffortAllowed, isMaxEffortAllowed } from "./modelCapabilities";

it.each(["claude-opus-5-6", "claude-sonnet-5-6", "claude-opus-5-5", "claude-sonnet-5-5", "claude-sonnet-5"])(
  "allows all effort levels for %s",
  (model) => {
    expect(isEffortSupported(model)).toBe(true);
    expect(isXhighEffortAllowed(model)).toBe(true);
    expect(isMaxEffortAllowed(model)).toBe(true);
  },
);

describe("isFastSupported", () => {
  it("disables fast mode for both 5.6 models on Anthropic", () => {
    for (const model of ["opus", "sonnet", "claude-opus-5-6", "claude-sonnet-5-6"]) {
      expect(isFastSupported(model), model).toBe(false);
    }
  });

  it("keeps fast mode on pinned Opus 5.5", () => {
    expect(isFastSupported("claude-opus-5-5")).toBe(true);
  });

  it("returns true for claude-opus-5 (demoted but still fast-capable)", () => {
    expect(isFastSupported("claude-opus-5")).toBe(true);
  });

  it("returns true for claude-opus-4-8 (demoted but still fast-capable)", () => {
    expect(isFastSupported("claude-opus-4-8")).toBe(true);
  });

  it("returns true for claude-opus-4-8[1m]", () => {
    expect(isFastSupported("claude-opus-4-8[1m]")).toBe(true);
  });

  it("returns false for claude-opus-4-6 (fast mode is Fable 5.2 / Opus 5.5 / Opus 5 / Opus 4.8 only)", () => {
    expect(isFastSupported("claude-opus-4-6")).toBe(false);
  });

  it("returns false for claude-opus-4-6[1m]", () => {
    expect(isFastSupported("claude-opus-4-6[1m]")).toBe(false);
  });

  it("returns false for claude-opus-4-7", () => {
    expect(isFastSupported("claude-opus-4-7")).toBe(false);
  });

  it("returns true for claude-fable-5-2 (fast mode is GA on Fable 5.2)", () => {
    expect(isFastSupported("claude-fable-5-2")).toBe(true);
  });

  it("has fast mode on Mythos 5.2 but not Mythos 5.1", () => {
    expect(isFastSupported("claude-mythos-5-2")).toBe(true);
    expect(isFastSupported("claude-mythos-5-1")).toBe(false);
  });

  it("offers every effort level on both Mythos models", () => {
    for (const id of ["claude-mythos-5-2", "claude-mythos-5-1"]) {
      expect(isEffortSupported(id), id).toBe(true);
      expect(isXhighEffortAllowed(id), id).toBe(true);
      expect(isMaxEffortAllowed(id), id).toBe(true);
    }
  });

  it("returns false for claude-fable-5 (no fast mode on Fable 5)", () => {
    expect(isFastSupported("claude-fable-5")).toBe(false);
  });

  it("returns false for claude-fable-5-1 (fast mode arrived with Fable 5.2)", () => {
    expect(isFastSupported("claude-fable-5-1")).toBe(false);
  });

  it("returns false for sonnet", () => {
    expect(isFastSupported("sonnet")).toBe(false);
  });

  it("returns false for haiku", () => {
    expect(isFastSupported("haiku")).toBe(false);
  });
});

describe("isEffortSupported", () => {
  it("returns true for opus", () => {
    expect(isEffortSupported("opus")).toBe(true);
  });

  it("returns true for claude-opus-5 (demoted but still effort-capable)", () => {
    expect(isEffortSupported("claude-opus-5")).toBe(true);
  });

  it("returns true for claude-opus-4-8", () => {
    expect(isEffortSupported("claude-opus-4-8")).toBe(true);
  });

  it("returns true for claude-opus-4-8[1m]", () => {
    expect(isEffortSupported("claude-opus-4-8[1m]")).toBe(true);
  });

  it("returns true for claude-fable-5", () => {
    expect(isEffortSupported("claude-fable-5")).toBe(true);
  });

  it("returns true for claude-fable-5-1", () => {
    expect(isEffortSupported("claude-fable-5-1")).toBe(true);
  });

  it("returns true for claude-fable-5-2", () => {
    expect(isEffortSupported("claude-fable-5-2")).toBe(true);
  });

  it("returns true for claude-fable-5[1m]", () => {
    expect(isEffortSupported("claude-fable-5[1m]")).toBe(true);
  });

  it("returns true for claude-opus-4-7", () => {
    expect(isEffortSupported("claude-opus-4-7")).toBe(true);
  });

  it("returns true for claude-opus-4-6", () => {
    expect(isEffortSupported("claude-opus-4-6")).toBe(true);
  });

  it("returns true for claude-opus-4-6[1m]", () => {
    expect(isEffortSupported("claude-opus-4-6[1m]")).toBe(true);
  });

  it("returns true for sonnet", () => {
    expect(isEffortSupported("sonnet")).toBe(true);
  });

  it("returns true for claude-sonnet-4-6 (demoted but still effort-capable)", () => {
    expect(isEffortSupported("claude-sonnet-4-6")).toBe(true);
  });

  it("returns true for claude-sonnet-4-6[1m]", () => {
    expect(isEffortSupported("claude-sonnet-4-6[1m]")).toBe(true);
  });

  it("returns false for haiku", () => {
    expect(isEffortSupported("haiku")).toBe(false);
  });

  it("returns false for unknown models", () => {
    expect(isEffortSupported("unknown-model")).toBe(false);
  });
});

describe("isXhighEffortAllowed", () => {
  it("returns true for opus", () => {
    expect(isXhighEffortAllowed("opus")).toBe(true);
  });

  it("returns true for claude-opus-5", () => {
    expect(isXhighEffortAllowed("claude-opus-5")).toBe(true);
  });

  it("returns true for claude-opus-4-8", () => {
    expect(isXhighEffortAllowed("claude-opus-4-8")).toBe(true);
  });

  it("returns true for claude-opus-4-8[1m]", () => {
    expect(isXhighEffortAllowed("claude-opus-4-8[1m]")).toBe(true);
  });

  it("returns true for claude-fable-5", () => {
    expect(isXhighEffortAllowed("claude-fable-5")).toBe(true);
  });

  it("returns true for claude-fable-5-1", () => {
    expect(isXhighEffortAllowed("claude-fable-5-1")).toBe(true);
  });

  it("returns true for claude-fable-5-2", () => {
    expect(isXhighEffortAllowed("claude-fable-5-2")).toBe(true);
  });

  it("returns true for claude-opus-4-7", () => {
    expect(isXhighEffortAllowed("claude-opus-4-7")).toBe(true);
  });

  it("returns false for claude-opus-4-6", () => {
    expect(isXhighEffortAllowed("claude-opus-4-6")).toBe(false);
  });

  it("returns false for claude-opus-4-6[1m]", () => {
    expect(isXhighEffortAllowed("claude-opus-4-6[1m]")).toBe(false);
  });

  it("returns true for the sonnet alias", () => {
    expect(isXhighEffortAllowed("sonnet")).toBe(true);
  });

  it("returns false for the demoted Sonnet 4.6 ids (no xhigh)", () => {
    expect(isXhighEffortAllowed("claude-sonnet-4-6")).toBe(false);
    expect(isXhighEffortAllowed("claude-sonnet-4-6[1m]")).toBe(false);
  });

  it("returns false for haiku", () => {
    expect(isXhighEffortAllowed("haiku")).toBe(false);
  });
});

describe("isMaxEffortAllowed", () => {
  it("returns true for opus", () => {
    expect(isMaxEffortAllowed("opus")).toBe(true);
  });

  it("returns true for claude-opus-5", () => {
    expect(isMaxEffortAllowed("claude-opus-5")).toBe(true);
  });

  it("returns true for claude-opus-4-8", () => {
    expect(isMaxEffortAllowed("claude-opus-4-8")).toBe(true);
  });

  it("returns true for claude-opus-4-8[1m]", () => {
    expect(isMaxEffortAllowed("claude-opus-4-8[1m]")).toBe(true);
  });

  it("returns true for claude-fable-5", () => {
    expect(isMaxEffortAllowed("claude-fable-5")).toBe(true);
  });

  it("returns true for claude-fable-5-1", () => {
    expect(isMaxEffortAllowed("claude-fable-5-1")).toBe(true);
  });

  it("returns true for claude-fable-5-2", () => {
    expect(isMaxEffortAllowed("claude-fable-5-2")).toBe(true);
  });

  it("returns true for claude-opus-4-7", () => {
    expect(isMaxEffortAllowed("claude-opus-4-7")).toBe(true);
  });

  it("returns true for claude-opus-4-6", () => {
    expect(isMaxEffortAllowed("claude-opus-4-6")).toBe(true);
  });

  it("returns true for claude-opus-4-6[1m]", () => {
    expect(isMaxEffortAllowed("claude-opus-4-6[1m]")).toBe(true);
  });

  it("returns true for sonnet", () => {
    expect(isMaxEffortAllowed("sonnet")).toBe(true);
  });

  it("returns true for claude-sonnet-4-6", () => {
    expect(isMaxEffortAllowed("claude-sonnet-4-6")).toBe(true);
  });

  it("returns true for claude-sonnet-4-6[1m]", () => {
    expect(isMaxEffortAllowed("claude-sonnet-4-6[1m]")).toBe(true);
  });

  it("returns false for haiku", () => {
    expect(isMaxEffortAllowed("haiku")).toBe(false);
  });
});
