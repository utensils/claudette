import { useTranslation } from "react-i18next";
import { AgentStatus } from "../ui";
import type { AgentStatusState } from "../../utils/agentStatusState";

/** Normalized lifecycle state shared by workflow agents and subagents. */
export type TaskState = "queued" | "progress" | "done" | "error" | "stopped";

/** The AgentStatus glyph for a task state. Each state gets its own glyph,
 *  so they read apart in greyscale. */
export function taskStateGlyph(state: string): AgentStatusState {
  switch (state) {
    case "done":
      return "done";
    case "error":
      return "stopped";
    case "progress":
      return "running";
    case "stopped":
      // Reconciled straggler: the run ended before this agent did. The dim
      // crescent keeps it apart from "queued" (never started) and from
      // "error" (a failure).
      return "sleeping";
    default:
      // Covers "queued" and any state we don't recognize: neither has
      // produced anything yet.
      return "idle";
  }
}

/** State glyph for workflow agent rows, Agent tool headers and their
 *  nested calls: the shared AgentStatus pixel glyph, so sub-agents read the
 *  same as sessions. The accessible name stays the task state. */
export function TaskStateIcon({
  state,
  label,
  className,
}: {
  state: string;
  /** Accessible name; defaults to the state itself. */
  label?: string;
  className?: string;
}) {
  const { t } = useTranslation("chat");
  const stateLabel = t(`task_state_${state || "queued"}`, {
    defaultValue: state || "queued",
  });
  return (
    <AgentStatus
      state={taskStateGlyph(state)}
      label={label ?? stateLabel}
      className={className}
    />
  );
}
