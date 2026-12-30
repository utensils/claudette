import { describe, expect, it } from "vitest";
import { readableName } from "./readableName";

describe("readableName", () => {
  it.each([
    ["request_changes", "Request changes"],
    ["open_PR", "Open PR"],
    ["a--b", "A b"],
    ["constructor", "Constructor"],
    ["", ""],
  ])("reads %j as %j", (id, name) => {
    expect(readableName(id)).toBe(name);
  });
});
