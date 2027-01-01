import type { TFunction } from "i18next";
import { describe, expect, it } from "vitest";
import type { ScheduledTask } from "../../services/tauri";
import { statusLabel } from "./SchedulerTaskRow";
import { canResume, taskStatus } from "./schedulerModel";

const t = ((key: string) => key) as unknown as TFunction<"scheduler">;

describe("a task whose creator was removed", () => {
  const task = {
    kind: "wakeup",
    enabled: false,
    disabled_reason: "starter_removed",
    failure_count: 0,
    last_run: null,
  } as ScheduledTask;

  it("says why it is off and can be resumed", () => {
    const status = taskStatus(task, false);
    expect(statusLabel(task, status, t)).toBe("status_disabled_starter_removed");
    expect(canResume(task)).toBe(true);
  });
});
