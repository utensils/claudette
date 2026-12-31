import { describe, expect, it } from "vitest";
import { isInheritedModel, modelFamily, modelLabel } from "./modelName";

describe("modelLabel", () => {
  it("names known and derived Claude ids", () => {
    expect(modelLabel("claude-opus-5-5")).toBe("Opus 5.5");
    expect(modelLabel("claude-sonnet-5-5[1m]")).toBe("Sonnet 5.5");
    expect(modelLabel("claude-opus-4-8")).toBe("Opus 4.8");
    expect(modelLabel("claude-mythos-5-1")).toBe("Mythos 5.1");
    expect(modelLabel("claude-haiku-4-5-20251001")).toBe("Haiku 4.5");
  });
  it("names a bare alias by family only and leaves other ids as they came", () => {
    expect(modelLabel("sonnet")).toBe("Sonnet");
    expect(modelLabel(" gpt-6.2-sol ")).toBe("gpt-6.2-sol");
  });
});

describe("modelFamily and inheritance", () => {
  it("maps ids to swatch families", () => {
    expect(modelFamily("claude-opus-5-5")).toBe("opus");
    expect(modelFamily("sonnet")).toBe("sonnet");
    expect(modelFamily("claude-fable-5-2")).toBe("fable");
    expect(modelFamily("claude-mythos-5-2")).toBe("mythos");
    expect(modelFamily("gpt-6.2-sol")).toBe("other");
    expect(modelFamily(null)).toBe("other");
  });
  it("draws only a parent-inherited model as inherited", () => {
    expect(isInheritedModel("parent")).toBe(true);
    for (const s of ["input", "definition", "provider", null, undefined] as const) {
      expect(isInheritedModel(s)).toBe(false);
    }
  });
});
