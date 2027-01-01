import { botName, type BotRunState } from "../chat/bots/botRunModel";
import { parseMessageRefs } from "../chat/documents/composerRefs";
import { storedTimeMs } from "../chat/proposalPlacement";
import type { BotTask } from "./botHomeModel";

export const filters = ["all", "needs_you", "working", "waiting", "done", "failed", "stopped"] as const;
export type TaskFilter = BotRunState | "all" | "today" | "finished";

export function taskText(task: BotTask) {
  return parseMessageRefs(task.run.message ?? "").text.trim();
}

export function matches(task: BotTask, filter: TaskFilter, midnight: number) {
  if (filter === "all") return true;
  if (filter === "finished") return task.run.ended_at !== null;
  if (filter === "today") return !!task.run.ended_at && storedTimeMs(task.run.ended_at) >= midnight;
  return task.state === filter;
}

export function searchTasks(tasks: BotTask[], query: string, projects: Map<string, string>) {
  const needle = query.trim().toLocaleLowerCase();
  if (!needle) return tasks;
  return tasks.filter((task) => [
    taskText(task), projects.get(task.workspace.repository_id), task.workspace.name, task.workspace.branch_name,
    ...task.agents.flatMap((agent) => [botName(agent), agent.bot]),
  ].some((field) => field?.toLocaleLowerCase().includes(needle)));
}

export function finishTrend(tasks: BotTask[], now: number) {
  const bins = Array<number>(12).fill(0);
  for (const { run } of tasks) {
    if (!run.ended_at) continue;
    const age = Math.floor((now - storedTimeMs(run.ended_at)) / (30 * 60_000));
    if (age >= 0 && age < bins.length) bins[bins.length - 1 - age]++;
  }
  return bins;
}
