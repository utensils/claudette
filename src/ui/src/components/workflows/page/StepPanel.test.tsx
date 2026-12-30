// @vitest-environment happy-dom
import "../../../i18n";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { ListedBot } from "../../../types/bots";
import type { WorkflowDefinition } from "../../../types/workflowDefinitions";
import { readWorkflow } from "../map";
import { StepPanel } from "./StepPanel";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const done = { type: "end", stage: "done" };
const agents = (over: Record<string, unknown> = {}) => ({
  type: "agents",
  stage: "in_flight",
  use: ["helper"],
  access: "read",
  report: "findings",
  on: { clean: "done" },
  ...over,
});
const command = (needsApproval: boolean) => ({
  type: "command",
  stage: "in_flight",
  run: ["make", "check"],
  needs_approval: needsApproval,
  on: { passed: "done" },
});
const scm = (action: string) => ({ type: "scm", stage: "in_flight", action, on: { created: "done" } });

const bot = (access: ListedBot["access"], over: Partial<ListedBot> = {}): ListedBot => ({
  source: "app",
  handle: "helper",
  bot: null,
  issues: [],
  shadowed_by: null,
  unavailable: null,
  approval: "not_needed",
  access,
  fingerprint: null,
  ...over,
});

describe("StepPanel", () => {
  let host: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
  });
  afterEach(async () => {
    await act(async () => root.unmount());
    host.remove();
  });

  async function show(step: unknown, bots: ListedBot[] = [bot("review")]) {
    const definition = { version: 1, id: "w", start: "it", steps: { it: step, done } } as unknown as WorkflowDefinition;
    await act(async () =>
      root.render(
        <StepPanel
          definition={definition}
          model={readWorkflow(definition)}
          stepId="it"
          bots={{ bots, partial: false }}
          written={definition}
          onSwapBot={() => {}}
        />,
      ),
    );
    return host.textContent ?? "";
  }
  const rows = () =>
    [...host.querySelectorAll("dl > div")].map((row) => [...row.children].map((c) => c.textContent).join(" | "));

  it("says whether an agent step reads or writes, and where each result goes", async () => {
    let text = await show(agents());
    expect(text).toContain("This step is meant to read only, not to change files.");
    expect(text).not.toContain("This step edits files.");
    expect(rows()).toEqual(["Clean | Done", "Problems | Asks you", "No answer | Retry once, then: Asks you"]);

    text = await show(agents({ access: "write", report: "worker", on: { completed: "done" } }), [bot("full")]);
    expect(text).toContain("This step edits files. It works alone in the workspace.");
    expect(text).not.toContain("meant to read only");
  });

  it("says a failed choice is not retried", async () => {
    await show(agents({ use: undefined, choose: "lua:review-router" }));
    expect(rows()).toContain("No bot can be picked | Asks you");
  });

  it.each([
    ["readonly", "Bot access: read-only"],
    ["review", "Bot access: read-only review"],
    ["standard", "Bot access: can edit files"],
    ["full", "Bot access: full, including running commands"],
  ] as const)("shows a %s bot as that", async (access, words) => {
    await show(agents(), [bot(access)]);
    expect([...host.querySelectorAll("li span")].map((s) => s.textContent)).toContain(words);
  });

  it("warns when the bot and the step disagree, either way", async () => {
    expect(await show(agents(), [bot("full")])).toContain("This bot can edit files, though the step");
    expect(await show(agents({ access: "write" }), [bot("review")])).toContain("This bot can only read");
    expect(await show(agents(), [bot("review")])).not.toContain("This bot can");
  });

  it("says a repository bot needs a trusted workspace", async () => {
    expect(await show(agents(), [bot("review", { source: "repository" })])).toContain("trusted workspace");
  });

  it("describes a gate, which has no failure", async () => {
    const text = await show({ type: "gate", stage: "in_flight", on: { approve: "done" } });
    expect(text).toContain("Nothing. It waits for your answer.");
    expect(rows()).toEqual(["Approve | Done"]);
  });

  it("says when a command runs and what it can change", async () => {
    let text = await show(command(true));
    expect(text).toContain("can change anything your account can.");
    expect(text).toContain("Only after you approve.");
    expect(text).not.toContain("Without asking you first.");
    expect(rows()).toEqual(["Pass | Done", "Fail | Asks you", "No answer | Retry once, then: Asks you"]);

    text = await show(command(false));
    expect(text).toContain("Without asking you first.");
    expect(text).not.toContain("Only after you approve.");
  });

  it("describes source control steps, whose other results are failures", async () => {
    expect(await show(scm("create_pull_request"))).toContain("Opens a pull request.");
    expect(rows()).toContain("Any other result | Asks you");
    expect(await show(scm("merge_branch"))).toContain("Source control action: Merge branch");
  });

  it("describes both ends", async () => {
    expect(await show(done)).toContain("The work is done.");
    expect(await show({ type: "end", stage: "cancelled" })).toContain("The run ends here with the work unfinished.");
  });
});
