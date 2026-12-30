import { describe, expect, it } from "vitest";
import { parseAcpApprovalOptions } from "./useAgentStreamLogic";

describe("parseAcpApprovalOptions", () => {
  it("reads kinds in any case, as the host does, and keeps an option without one", () => {
    expect(
      parseAcpApprovalOptions([
        { optionId: "o", name: "Allow once", kind: " Allow_Once " },
        { optionId: "x", name: "Go on" },
        { optionId: "n", kind: "reject_once" },
        { optionId: " ", name: "Blank", kind: "allow_once" },
      ]),
    ).toEqual([
      { optionId: "o", label: "Allow once", kind: "allow_once" },
      { optionId: "x", label: "Go on", kind: "" },
      { optionId: "n", label: "n", kind: "reject_once" },
    ]);
  });
});
