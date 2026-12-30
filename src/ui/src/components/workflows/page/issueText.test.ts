import { describe, expect, it } from "vitest";
import i18n from "../../../i18n";
import { issueText } from "./issueText";

const t = i18n.getFixedT("en", "workflows");
const tMap = i18n.getFixedT("en", "workflowMap");

describe("issueText", () => {
  it("puts fields, steps and results in words, never as written", () => {
    expect(
      issueText(t, tMap, {
        code: "limit_out_of_range",
        step: "fix_it",
        field: "max_rounds",
        value: 99,
        min: 1,
        max: 10,
      }),
    ).toBe("Step Fix it: The round limit must be from 1 to 10, not 99.");
    expect(issueText(t, tMap, { code: "unknown_target", step: "defaults", outcome: "failed", target: "no_one" })).toBe(
      "Failure settings: The result Fail leads to No one, which does not exist.",
    );
  });

  it("says in plain words that a file has something unreadable, with the detail labelled", () => {
    expect(issueText(t, tMap, { code: "malformed", message: "unknown field `x`" })).toBe(
      "The file has something this version of Claudette cannot read. Technical detail: unknown field `x`",
    );
  });
});
