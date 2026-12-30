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

  const labels = (el: HTMLElement) =>
    [...el.querySelectorAll<HTMLElement>('span[aria-hidden="true"][style*="width"]')].map((s) => s.textContent);

  it("labels a result that is not the only possible one, and says where the rest go", async () => {
    const definition = {
      start: "test",
      steps: {
        test: { type: "command", needs_approval: false, run: ["t"], on: { failed: "fix" } },
        fix: { type: "agents", report: "findings", on: { blocking: "done" } },
        done: { type: "end", stage: "done" },
      },
    };
    const { container } = await renderUi(<WorkflowMap definition={definition} />);
    expect(labels(container)).toEqual(expect.arrayContaining(["Fail", "Problems"]));
    expect(step(container, "test").textContent).toContain("Pass: asks you");
    expect(spoken(container, "test")).toContain("Pass: asks you.");
    expect(step(container, "fix").textContent).toContain("Clean: asks you");
  });

  it("says where unhandled results go in the map and the list", async () => {
    const { container } = await renderUi(<WorkflowMap definition={builtins.planToPr} />);
    const note = "Needs a decision, Blocked: asks you";
    expect(step(container, "implement").textContent).toContain(note);
    expect(spoken(container, "implement")).toContain(note);
    expect(step(container, "plan").textContent).not.toContain("asks you");
    // Text in the step, not another line: eleven steps' routes and no more.
    expect(container.querySelector('button[data-step="ask_owner"]')).toBeNull();
    await actUi(() => radio(container, "List").click());
    expect(step(container, "implement").textContent).toContain(note);
  });

  it("names the failure step unhandled results go to", async () => {
    const definition = {
      start: "test",
      defaults: { failed: { retry: 1, then: "rescue" } },
      steps: {
        test: { type: "command", needs_approval: false, run: ["t"], on: { passed: "done" } },
        rescue: { type: "gate", title: "Look into it", on: { approve: "test" } },
        done: { type: "end", stage: "done" },
      },
    };
    const { container } = await renderUi(<WorkflowMap definition={definition} />);
    expect(step(container, "test").textContent).toContain("Fail: goes to Look into it");
  });

  it("shows that a command waits for approval, and keeps its command line", async () => {
    const run = (needs_approval?: boolean) => ({
      start: "a",
      steps: { a: { type: "command", run: ["make", "release"], needs_approval, on: { passed: "a" } } },
    });
    const { container, rerender } = await renderUi(<WorkflowMap definition={run()} />);
    expect(step(container, "a").textContent).toContain('"make" "release"');
    expect(step(container, "a").textContent).toContain("Only after you approve");
    await rerender(<WorkflowMap definition={run(false)} />);
    expect(step(container, "a").textContent).not.toContain("Only after you approve");
  });

  it("renders a bounded page for a huge definition", async () => {
    const many = <T,>(value: T) => Object.fromEntries(Array.from({ length: 5000 }, (_, i) => [`n${i}`, value]));
    const { container, rerender } = await renderUi(
      <WorkflowMap definition={{ start: "n0", steps: many(null) }} />,
    );
    expect(steps(container)).toHaveLength(100);
    expect(container.textContent).toContain("And 4900 more");
    expect(container.querySelectorAll("[data-measure]")).toHaveLength(0);
    expect(container.querySelectorAll("*").length).toBeLessThan(2000);

    await rerender(<WorkflowMap definition={{ start: "a", steps: { a: { type: "gate", on: many("gone") } } }} />);
    expect(container.textContent).toContain("And 4988 more");
    expect(container.querySelectorAll("*").length).toBeLessThan(200);
  });

  it.each([
    ["a round limit that is not a number", { type: "agents", max_rounds: "3", on: {} }, undefined],
    ["an exhausted target that is not a name", { type: "agents", exhausted: 7, on: {} }, undefined],
    ["an unknown report", { type: "agents", report: "poem", on: {} }, undefined],
    ["a failure target that is not a name", { type: "end" }, { failed: { then: 5 } }],
  ])("marks %s as unreadable", async (_name, a, defaults) => {
    const { container } = await renderUi(<WorkflowMap definition={{ start: "a", defaults, steps: { a } }} />);
    expect(container.querySelector('[role="status"]')!.textContent).toContain("could not be read");
  });

  it("keeps focus on the same step when the map becomes the list", async () => {
    let width = 1000;
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockImplementation(() => width);
    const element = () => <WorkflowMap definition={builtins.planToPr} />;
    const { container, rerender } = await renderUi(element());
    await actUi(() => step(container, "review").focus());
    width = 400;
    await rerender(element());
    expect(lines(container)).toHaveLength(0);
    expect(document.activeElement).toBe(step(container, "review"));
  });
});
