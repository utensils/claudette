// @vitest-environment happy-dom

import { afterEach, describe, expect, it, vi } from "vitest";
import type { TFunction } from "i18next";
import type { ScheduledTask } from "../../services/tauri";
import { cleanupUi, renderUi } from "../ui/test-render";
import type { Agenda } from "./calendarModel";
import type { TaskContext } from "./calendarFormat";
import { SchedulerAgenda } from "./SchedulerAgenda";
import { wakesToRun } from "./schedulerModel";

const NOW = new Date(2026, 11, 16, 7, 0, 0).getTime();
const FIRE = new Date(2026, 11, 20, 6, 0, 0).getTime();

function makeTask(id: string, over: Partial<ScheduledTask> = {}): ScheduledTask {
  return {
    id,
    kind: "cron",
    recurring: false,
    name: `task-${id}`,
    prompt: "p",
    workspace_id: "w1",
    create_new_workspace: false,
    enabled: true,
    ...over,
  } as ScheduledTask;
}

function ctx(tasks: ScheduledTask[], asleep: string[]): TaskContext {
  return {
    byId: new Map(tasks.map((x) => [x.id, x])),
    statusOf: () => "active",
    workspaceLabel: () => "main",
    targetLabel: () => "t",
    backendLabel: () => null,
    sessionName: () => "s",
    asleepWorkspaceIds: new Set(asleep),
    busyId: null,
    onOpenSession: vi.fn(),
    onRun: vi.fn(),
    onEdit: vi.fn(),
    onPause: vi.fn(),
    onResume: vi.fn(),
    onDelete: vi.fn(),
    t: ((key: string) => key) as unknown as TFunction<"scheduler">,
    lang: "en",
  };
}

function agendaFor(tasks: ScheduledTask[]): Agenda {
  return {
    repeating: [],
    groups: [
      {
        day: new Date(2026, 11, 20),
        rows: tasks.map((x) => ({ key: `${x.id}:${FIRE}`, taskId: x.id, atMs: FIRE, more: 0 })),
      },
    ],
  };
}

afterEach(cleanupUi);

describe("wakesToRun", () => {
  it("is true only for a task aimed at a sleeping, existing workspace", () => {
    const asleep = new Set(["w1"]);
    expect(wakesToRun(makeTask("a"), asleep)).toBe(true);
    expect(wakesToRun(makeTask("b", { workspace_id: "w2" }), asleep)).toBe(false);
    expect(wakesToRun(makeTask("c", { create_new_workspace: true }), asleep)).toBe(false);
    expect(wakesToRun(makeTask("d", { workspace_id: null }), asleep)).toBe(false);
    expect(wakesToRun(makeTask("e", { enabled: false }), asleep)).toBe(false);
  });
});

describe("SchedulerAgenda wakes to run", () => {
  it("marks only fires whose workspace is asleep", async () => {
    const tasks = [makeTask("a"), makeTask("b", { workspace_id: "w2" })];
    const { container } = await renderUi(
      <SchedulerAgenda
        agenda={agendaFor(tasks)}
        attention={[]}
        paused={[]}
        days={7}
        now={NOW}
        ctx={ctx(tasks, ["w1"])}
        keyFor={(r) => r.key}
        selectedKey={null}
        onSelect={vi.fn()}
      />,
    );
    const marks = container.querySelectorAll('[data-testid="agenda-wakes-to-run"]');
    expect(marks).toHaveLength(1);
    expect(marks[0].textContent).toBe("agenda_wakes_to_run");
    expect(marks[0].closest("button")?.textContent).toContain("task-a");
  });
});
