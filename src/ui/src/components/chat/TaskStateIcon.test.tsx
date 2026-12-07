// @vitest-environment happy-dom

import { afterEach, describe, expect, it } from "vitest";
import { cleanupUi, renderUi } from "../ui/test-render";
import { TaskStateIcon, taskStateGlyph } from "./TaskStateIcon";

afterEach(cleanupUi);

describe("taskStateGlyph", () => {
  it("gives each task state its own AgentStatus glyph", () => {
    const states = ["queued", "progress", "done", "error", "stopped"];
    expect(states.map(taskStateGlyph)).toEqual(["idle", "running", "done", "stopped", "sleeping"]);
    expect(new Set(states.map(taskStateGlyph)).size).toBe(states.length);
  });

  it("treats an unknown state as not started", () => {
    expect(taskStateGlyph("")).toBe("idle");
    expect(taskStateGlyph("mystery")).toBe("idle");
  });
});

describe("TaskStateIcon", () => {
  it("renders the pixel glyph with the task state as its name", async () => {
    const { container } = await renderUi(<TaskStateIcon state="error" label="failed" />);
    const glyph = container.querySelector('[role="img"]');
    expect(glyph?.getAttribute("data-state")).toBe("stopped");
    expect(glyph?.getAttribute("aria-label")).toBe("failed");
    expect(glyph?.textContent).toBe("");
  });
});
