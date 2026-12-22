import { describe, expect, it } from "vitest";
import { documentsCountText, scheduledStatus } from "./sidebarNavModel";

const none = { attention: 0, running: 0, looping: 0, scheduled: 0 };

describe("scheduledStatus", () => {
  it("puts something that needs attention first", () => {
    expect(scheduledStatus({ attention: 2, running: 1, looping: 3, scheduled: 1 })).toEqual({
      kind: "attention",
      count: 2,
    });
  });

  it("shows a run in progress before the armed count", () => {
    expect(scheduledStatus({ ...none, running: 1, looping: 2 })).toEqual({ kind: "running" });
  });

  it("falls back to the number armed, looping and scheduled together", () => {
    expect(scheduledStatus({ ...none, looping: 2, scheduled: 1 })).toEqual({
      kind: "armed",
      count: 3,
    });
  });

  it("says nothing with nothing armed", () => {
    expect(scheduledStatus(none)).toBeNull();
  });
});

describe("documentsCountText", () => {
  it("shows nothing at zero", () => {
    expect(documentsCountText(0)).toBeNull();
  });

  it("shows the count up to 99", () => {
    expect(documentsCountText(4)).toBe("4");
    expect(documentsCountText(99)).toBe("99");
  });

  it("caps at 99+", () => {
    expect(documentsCountText(100)).toBe("99+");
  });
});
