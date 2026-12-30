// @vitest-environment happy-dom

import { afterEach, describe, expect, it, vi } from "vitest";
import "../../../i18n";
import { actUi, cleanupUi, renderUi } from "../../ui/test-render";
import { builtins } from "./fixtures";
import { WorkflowMap } from "./WorkflowMap";

afterEach(async () => {
  await cleanupUi();
  vi.restoreAllMocks();
});

const steps = (el: HTMLElement) => [...el.querySelectorAll<HTMLButtonElement>("button[aria-describedby]")];
const step = (el: HTMLElement, id: string) => el.querySelector<HTMLButtonElement>(`button[data-step="${id}"]`)!;
const spoken = (el: HTMLElement, id: string) =>
  document.getElementById(step(el, id).getAttribute("aria-describedby")!)!.textContent;
const radio = (el: HTMLElement, name: string) =>
  [...el.querySelectorAll<HTMLButtonElement>('[role="radio"]')].find((b) => b.textContent === name)!;
const lines = (el: HTMLElement) => el.querySelectorAll("path[data-line]");

describe("WorkflowMap", () => {
  it("reads the main path first, then the side steps", async () => {
    const { container } = await renderUi(<WorkflowMap definition={builtins.planToPr} />);
    expect(steps(container).map((b) => b.dataset.step)).toEqual([
      "plan", "approve_plan", "implement", "checks", "review", "approve", "open_pr", "done",
      "incorporate", "ask_rounds", "stopped",
    ]);
    expect(lines(container).length).toBeGreaterThan(0);
  });

  it("says each step's type and where each result leads", async () => {
    const { container } = await renderUi(<WorkflowMap definition={builtins.planToPr} />);
    expect(spoken(container, "plan")).toBe("Starts here. Bot step. Ready leads to Approve plan. ");
    expect(spoken(container, "review")).toBe("Bot step. Clean leads to Approve. Problems leads to Incorporate. ");
    expect(spoken(container, "incorporate")).toContain("Out of rounds leads to Ask rounds.");
    expect(step(container, "implement").textContent).toContain("Edits");
    expect(step(container, "review").textContent).toContain("Picked by Review router");
    expect(container.textContent).not.toMatch(/request_changes|approve_plan|max_rounds/);
  });

  it("prefers titles, and names unknown results from their ids", async () => {
    const definition = {
      title: "Ship it",
      start: "a",
      steps: {
        a: { type: "gate", title: "Look at it", on: { approve: "b", "send_it-back": "a" } },
        b: { type: "end", stage: "done", title: "Shipped" },
      },
    };
    const { container } = await renderUi(<WorkflowMap definition={definition} />);
    expect(container.querySelector('[role="group"]')!.getAttribute("aria-label")).toBe("Map of Ship it");
    expect(step(container, "a").textContent).toContain("Look at it");
    expect(spoken(container, "a")).toContain("Approve leads to Shipped. Send it back leads to Look at it.");
  });

  it("names ids that are all separators by their spelling", async () => {
    const definition = {
      start: "_",
      steps: { _: { type: "gate", on: { "--": "done" } }, done: { type: "end", stage: "done" } },
    };
    const { container } = await renderUi(<WorkflowMap definition={definition} />);
    expect(step(container, "_").textContent).toContain("_");
    expect(spoken(container, "_")).toContain("-- leads to Done.");
  });

  it("selects a step, controlled or not", async () => {
    const onSelect = vi.fn();
    const { container, rerender } = await renderUi(
      <WorkflowMap definition={builtins.quickReview} onSelectStep={onSelect} />,
    );
    // Steps are real buttons, so Enter and Space click them.
    expect(step(container, "review").tagName).toBe("BUTTON");
    await actUi(() => step(container, "review").click());
    expect(onSelect).toHaveBeenCalledWith("review");
    expect(step(container, "review").getAttribute("aria-pressed")).toBe("true");

    await rerender(<WorkflowMap definition={builtins.quickReview} selectedStep="done" />);
    expect(step(container, "review").getAttribute("aria-pressed")).toBe("false");
    expect(step(container, "done").getAttribute("aria-pressed")).toBe("true");
  });

  it("switches to the list and back", async () => {
    const { container } = await renderUi(<WorkflowMap definition={builtins.planToPr} />);
    await actUi(() => radio(container, "List").click());
    expect(lines(container)).toHaveLength(0);
    expect(steps(container)).toHaveLength(11);
    expect(container.textContent).toContain("Request changes→Incorporate");
    await actUi(() => radio(container, "Map").click());
    expect(lines(container).length).toBeGreaterThan(0);
  });

  it("uses the list when the map is wider than the space", async () => {
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(400);
    const { container } = await renderUi(<WorkflowMap definition={builtins.planToPr} />);
    expect(lines(container)).toHaveLength(0);
    expect(radio(container, "Map").disabled).toBe(true);
    expect(radio(container, "List").getAttribute("aria-checked")).toBe("true");
  });

  it("marks steps nothing leads to, and missing targets on the step naming them", async () => {
    const definition = {
      start: "a",
      steps: {
        a: { type: "gate", on: { approve: "gone" } },
        lonely: { type: "gate", on: { approve: "a" } },
      },
    };
    const { container } = await renderUi(<WorkflowMap definition={definition} />);
    expect(container.querySelector("section h3")!.textContent).toBe("Nothing leads to these");
    expect(container.querySelector("section")!.querySelector('button[data-step="lonely"]')).not.toBeNull();
    expect(step(container, "a").textContent).toContain("Approve leads to a missing step: gone");
  });

  it.each([
    ["no valid start", { start: "x", steps: { a: { type: "end" } } }, "no valid first step"],
    ["a malformed step", { start: "a", steps: { a: { type: "end" }, b: null } }, "could not be read"],
  ])("lists the steps when there is %s", async (_name, definition, reason) => {
    const { container } = await renderUi(<WorkflowMap definition={definition} />);
    expect(container.querySelector('[role="status"]')!.textContent).toContain(reason);
    expect(container.querySelector('[role="radiogroup"]')).toBeNull();
    expect(step(container, "a")).not.toBeNull();
  });

  it.each([null, "text", [], { steps: 4 }])("shows a note rather than nothing for %j", async (definition) => {
    const { container } = await renderUi(<WorkflowMap definition={definition} />);
    expect(container.textContent).toContain("no steps to show");
  });

  it("lets a later page decorate steps and put controls on lines", async () => {
    const { container } = await renderUi(
      <WorkflowMap
        definition={builtins.quickReview}
        decorateStep={(id) => (id === "review" ? { tone: "running", detail: "Round 1", badge: <i>live</i> } : undefined)}
        lineTone={() => "done"}
        lineControl={(line) => line.drop && <button type="button">{`add after ${line.from}`}</button>}
      />,
    );
    expect(step(container, "review").textContent).toContain("Round 1");
    expect(step(container, "review").textContent).toContain("live");
    expect(lines(container)[0].getAttribute("class")).toContain("line_done");
    expect(container.textContent).toContain("add after review");
  });
});
