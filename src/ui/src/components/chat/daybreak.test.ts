import { describe, expect, it } from "vitest";
import { daybreakStatus, daybreakSupport, modelDaybreakSupport } from "./daybreak";
import type { Model } from "./modelRegistry";

describe("daybreakSupport", () => {
  it.each([
    [["standard", "daybreakBlue"], "available", "optional"],
    [["standard", "daybreakRed"], "available", "optional"],
    [["daybreakBlue"], "available", "required"],
    [["standard"], "enrollmentRequired", "not-enrolled"],
    [["standard"], "unavailableForModel", "unsupported"],
    [["standard", "daybreakGreen"], "somethingNew", "unsupported"],
  ] as const)("%j with %s is %s", (programs, availability, expected) => {
    expect(daybreakSupport({ programs: [...programs], availability })).toBe(expected);
  });

  it("applies only to models that run on Codex and report access", () => {
    const model: Model = {
      id: "gpt-6-sol",
      label: "GPT-6 Sol",
      group: "Codex",
      extraUsage: false,
      contextWindowTokens: 272_000,
      runtimeHarness: "codex_app_server",
      cyberAccess: { programs: ["standard", "daybreakBlue"] },
    };
    expect(modelDaybreakSupport(model)).toBe("optional");
    expect(modelDaybreakSupport({ ...model, runtimeHarness: "claude_code" })).toBeUndefined();
    expect(modelDaybreakSupport({ ...model, cyberAccess: undefined })).toBeUndefined();
    expect(modelDaybreakSupport(undefined)).toBeUndefined();
  });
});

describe("daybreakStatus", () => {
  it.each([
    [true, false, "on"],
    [false, true, "off"],
    [null, true, "on"],
    [undefined, false, "off"],
    [null, null, "auto"],
  ] as const)("chat choice %s over Codex preference %s is %s", (choice, codexDefault, expected) => {
    expect(daybreakStatus("optional", choice, codexDefault)).toBe(expected);
  });

  it("reports what the model allows over any choice", () => {
    expect(daybreakStatus("unsupported", true, true)).toBe("unsupported");
    expect(daybreakStatus("required", false, false)).toBe("required");
  });
});
