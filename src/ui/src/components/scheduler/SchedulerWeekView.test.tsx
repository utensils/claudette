// @vitest-environment happy-dom

import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { TFunction } from "i18next";
import type { ScheduledTask } from "../../services/tauri";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { layoutWeek, viewRange } from "./calendarModel";
import type { TaskContext } from "./calendarFormat";
import { SchedulerWeekView } from "./SchedulerWeekView";

function makeTask(overrides: Partial<ScheduledTask> = {}): ScheduledTask {
  return {
    id: "t1",
    chat_session_id: null,
    workspace_id: "w1",
    repository_id: "r1",
    create_new_session: true,
    create_new_workspace: false,
    kind: "cron",
    name: "Triage new issues",
    prompt: "Label new issues",
    reason: null,
    fire_at: null,
    cron_expr: "0 9 * * *",
    recurring: true,
    enabled: true,
    created_at: "2026-10-30T10:00:00Z",
    updated_at: "2026-10-30T10:00:00Z",
    last_fired_at: null,
    next_fire_at: null,
    failure_count: 0,
    last_failed_at: null,
    last_error: null,
    disabled_reason: null,
    backend_id: null,
    model: null,
    human_schedule: null,
    last_run: null,
    ...overrides,
  };
}

const at = (d: number, h: number) => new Date(2027, 0, d, h).getTime();
const iso = (ms: number) => new Date(ms).toISOString();

const tasks = [
  makeTask(),
  makeTask({ id: "t2", name: "Check PR", kind: "wakeup", recurring: false, cron_expr: null }),
];
const days = viewRange(new Date(2027, 0, 11), 7).days;
const calendar = {
  from: iso(at(11, 0)),
  to: iso(at(18, 0)),
  projections: [
    { task_id: "t1", fires: [iso(at(12, 9)), iso(at(13, 9))], truncated: false, paused: false },
    { task_id: "t2", fires: [iso(at(12, 16))], truncated: false, paused: false },
  ],
  runs: [],
};

function makeCtx(onRun = vi.fn()): TaskContext {
  return {
    byId: new Map(tasks.map((x) => [x.id, x])),
    statusOf: () => "active",
    workspaceLabel: () => "main",
    targetLabel: () => "new session each run",
    backendLabel: () => null,
    sessionName: () => "s",
    asleepWorkspaceIds: new Set<string>(),
    busyId: null,
    onOpenSession: vi.fn(),
    onRun,
    onEdit: vi.fn(),
    onPause: vi.fn(),
    onResume: vi.fn(),
    onDelete: vi.fn(),
    t: ((key: string) => key) as unknown as TFunction<"scheduler">,
    lang: "en",
  };
}

function Harness({ ctx }: { ctx: TaskContext }) {
  const [selected, setSelected] = useState<string | null>(null);
  const layout = layoutWeek(calendar, days, tasks, new Set(["t1", "t2"]), () => "active");
  return (
    <SchedulerWeekView
      layout={layout}
      now={at(11, 8)}
      ctx={ctx}
      selectedKey={selected}
      onSelect={setSelected}
      showsPast={false}
    />
  );
}

afterEach(cleanupUi);

describe("SchedulerWeekView", () => {
  it("draws a chip per fire on its day, in time order", async () => {
    const { container } = await renderUi(<Harness ctx={makeCtx()} />);
    const chips = [...container.querySelectorAll<HTMLButtonElement>("[data-chip]")];
    expect(chips.map((c) => c.textContent)).toEqual(["Triage new issues", "Check PR", "Triage new issues"]);
  });

  it("opens a card on click, acts from it, and closes on Escape", async () => {
    const onRun = vi.fn();
    const { container } = await renderUi(<Harness ctx={makeCtx(onRun)} />);
    const chip = container.querySelector<HTMLButtonElement>("[data-chip]")!;
    await actUi(() => chip.click());
    const card = container.querySelector<HTMLElement>("[role=dialog]")!;
    expect(card.getAttribute("aria-label")).toBe("Triage new issues");
    expect(chip.getAttribute("aria-expanded")).toBe("true");

    const run = [...card.querySelectorAll("button")].find((b) => b.textContent === "run_now")!;
    await actUi(() => run.click());
    expect(onRun).toHaveBeenCalledWith(tasks[0]);

    const edit = [...card.querySelectorAll("button")].find((b) => b.textContent === "edit");
    expect(edit).toBeDefined();

    await actUi(() => {
      card.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(container.querySelector("[role=dialog]")).toBeNull();
  });

  it("asks for confirmation before deleting", async () => {
    const ctx = makeCtx();
    const { container } = await renderUi(<Harness ctx={ctx} />);
    await actUi(() => container.querySelector<HTMLButtonElement>("[data-chip]")!.click());
    const del = () =>
      [...container.querySelectorAll("[role=dialog] button")].find((b) =>
        ["delete", "delete_confirm"].includes(b.textContent ?? ""),
      ) as HTMLButtonElement;
    await actUi(() => del().click());
    expect(ctx.onDelete).not.toHaveBeenCalled();
    expect(del().textContent).toBe("delete_confirm");
    await actUi(() => del().click());
    expect(ctx.onDelete).toHaveBeenCalledWith(tasks[0]);
  });

  it("moves focus between chips with the arrow keys", async () => {
    const { container } = await renderUi(<Harness ctx={makeCtx()} />);
    const chips = [...container.querySelectorAll<HTMLButtonElement>("[data-chip]")];
    chips[0].focus();
    await actUi(() => {
      chips[0].dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    expect(document.activeElement).toBe(chips[1]);
    await actUi(() => {
      chips[1].dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true }));
    });
    expect(document.activeElement).toBe(chips[0]);
  });
});
