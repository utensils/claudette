import { describe, expect, it } from "vitest";
import { changesBaseLabel, changesChurn, splitChangePath } from "./changesSummaryModel";

describe("changesChurn", () => {
  it("sums additions and deletions, skipping missing counts", () => {
    expect(
      changesChurn([
        { additions: 10, deletions: 2 },
        { deletions: 5 },
        { additions: 3 },
      ]),
    ).toEqual({ added: 13, removed: 7 });
    expect(changesChurn([])).toEqual({ added: 0, removed: 0 });
  });
});

describe("splitChangePath", () => {
  it("splits name and directory", () => {
    expect(splitChangePath("src/ui/App.tsx")).toEqual({ name: "App.tsx", dir: "src/ui" });
    expect(splitChangePath("README.md")).toEqual({ name: "README.md", dir: "" });
    expect(splitChangePath("src\\win\\a.rs")).toEqual({ name: "a.rs", dir: "src/win" });
  });
});

describe("changesBaseLabel", () => {
  it("drops the remote prefix", () => {
    expect(changesBaseLabel("origin/main")).toBe("main");
    expect(changesBaseLabel("develop")).toBe("develop");
    expect(changesBaseLabel(undefined)).toBeNull();
  });
});
