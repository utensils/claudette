import type { ListedBot } from "../../../types/bots";
import type { BotRow, WorkflowRow } from "../../../types/bundle";
import type { ListedWorkflow } from "../../../types/workflowDefinitions";

/** How an export names `bot`, one of `all`, even when another bot overrides it. */
export function botRow(all: ListedBot[], bot: ListedBot): BotRow {
  const { source, handle } = bot;
  const same = all.filter((b) => b.source === source && b.handle === handle);
  return { source, handle, nth: Math.max(0, same.indexOf(bot)) };
}

/** How an export names `workflow`, one of `all`, even when another overrides it. */
export function workflowRow(all: ListedWorkflow[], workflow: ListedWorkflow): WorkflowRow {
  const { source, id } = workflow;
  const same = all.filter((w) => w.source === source && w.id === id);
  return { source, id, nth: Math.max(0, same.indexOf(workflow)) };
}
