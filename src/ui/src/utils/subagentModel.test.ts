import { describe, expect, it } from "vitest";
import {
  isInheritedModel,
  modelFamily,
  refineSubagentModel,
  sameModelFamily,
  subagentModelLabel,
} from "./subagentModel";

describe("subagentModelLabel", () => {
  it("names the current Claude models", () => {
    expect(subagentModelLabel("claude-opus-5-6")).toBe("Opus 5.6");
    expect(subagentModelLabel("claude-sonnet-5-6")).toBe("Sonnet 5.6");
    expect(subagentModelLabel("claude-opus-5-5")).toBe("Opus 5.5");
    expect(subagentModelLabel("claude-sonnet-5-5")).toBe("Sonnet 5.5");
    expect(subagentModelLabel("claude-haiku-5-5")).toBe("Haiku 5.5");
    expect(subagentModelLabel("claude-fable-5-2")).toBe("Fable 5.2");
    expect(subagentModelLabel("claude-mythos-5-2")).toBe("Mythos 5.2");
    expect(subagentModelLabel("claude-mythos-5-1")).toBe("Mythos 5.1");
  });

  it("names other Claude ids from the id, ignoring [1m] and dates", () => {
    expect(subagentModelLabel("claude-opus-4-8[1m]")).toBe("Opus 4.8");
    expect(subagentModelLabel("claude-haiku-4-5-20251001")).toBe("Haiku 4.5");
  });

  it("names a bare alias by family only, never guessing its version", () => {
    expect(subagentModelLabel("sonnet")).toBe("Sonnet");
    expect(subagentModelLabel("haiku")).toBe("Haiku");
  });

  it("shows provider ids as they come", () => {
    expect(subagentModelLabel("gpt-5.5")).toBe("gpt-5.5");
  });
});

describe("modelFamily", () => {
  it("maps ids and aliases to a swatch family", () => {
    expect(modelFamily("claude-opus-5-5")).toBe("opus");
    expect(modelFamily("sonnet")).toBe("sonnet");
    expect(modelFamily("sonnet[1m]")).toBe("sonnet");
    expect(modelFamily("claude-haiku-4-5-20251001")).toBe("haiku");
    expect(modelFamily("claude-fable-5-2")).toBe("fable");
    expect(modelFamily("claude-mythos-5-2")).toBe("mythos");
    expect(modelFamily("gpt-5.5")).toBe("other");
  });

  it("compares families loosely", () => {
    expect(sameModelFamily("sonnet", "claude-sonnet-5-5")).toBe(true);
    expect(sameModelFamily("sonnet[1m]", "claude-sonnet-4-6")).toBe(true);
    expect(sameModelFamily("haiku", "claude-sonnet-5-5")).toBe(false);
    expect(sameModelFamily("gpt-5.5", "gpt-5.5")).toBe(true);
  });
});

describe("refineSubagentModel", () => {
  it("keeps the backend's source and shows the observed concrete id", () => {
    expect(
      refineSubagentModel({ model: "haiku", source: "input" }, "claude-haiku-5-5", "claude-sonnet-5-5"),
    ).toEqual({ model: "claude-haiku-5-5", source: "input" });
    expect(
      refineSubagentModel({ model: "sonnet", source: "parent" }, "claude-sonnet-5-5", "claude-sonnet-5-5"),
    ).toEqual({ model: "claude-sonnet-5-5", source: "parent" });
  });

  it("calls a model a built-in definition's when it differs from the inherited one", () => {
    expect(
      refineSubagentModel({ model: "opus", source: "parent" }, "claude-haiku-5-5", "claude-opus-5-5"),
    ).toEqual({ model: "claude-haiku-5-5", source: "definition" });
  });

  it("uses the resolution as is until a message reports the model", () => {
    expect(refineSubagentModel({ model: "sonnet", source: "definition" }, null, null)).toEqual({
      model: "sonnet",
      source: "definition",
    });
    expect(refineSubagentModel(null, null, null)).toBeNull();
  });

  it("falls back to the observed model when nothing was resolved", () => {
    expect(refineSubagentModel(null, "claude-opus-5-5", "claude-opus-5-5")).toEqual({
      model: "claude-opus-5-5",
      source: "parent",
    });
  });

  it("marks only inherited models as dashed", () => {
    expect(isInheritedModel("parent")).toBe(true);
    expect(isInheritedModel("input")).toBe(false);
    expect(isInheritedModel("definition")).toBe(false);
    expect(isInheritedModel(null)).toBe(false);
  });
});
