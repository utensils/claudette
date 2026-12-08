import { extractToolSummary, relativizePath } from "../hooks/toolSummary";

/** Longest target shown before it is cut with an ellipsis. */
export const AGENT_ACTION_TARGET_MAX = 64;

export interface AgentAction {
  tool: string;
  /** What the tool acted on, relative to the worktree and truncated.
   *  Empty when the input names nothing useful. */
  target: string;
}

function str(value: unknown): string {
  return typeof value === "string" ? value.trim() : "";
}

function firstLine(text: string): string {
  return text.split(/\r?\n/).find((line) => line.trim())?.trim() ?? "";
}

/** Cut to `max` characters, ending in an ellipsis. */
export function truncateText(text: string, max: number = AGENT_ACTION_TARGET_MAX): string {
  return text.length > max ? `${text.slice(0, Math.max(1, max - 1)).trimEnd()}…` : text;
}

function inputObject(input: unknown): Record<string, unknown> {
  if (input && typeof input === "object" && !Array.isArray(input)) {
    return input as Record<string, unknown>;
  }
  if (typeof input === "string") {
    try {
      const parsed: unknown = JSON.parse(input);
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        return parsed as Record<string, unknown>;
      }
    } catch {
      return {};
    }
  }
  return {};
}

function rawTarget(toolName: string, input: Record<string, unknown>): string {
  switch (toolName) {
    case "Bash":
      return firstLine(str(input.command));
    case "Read": {
      const path = str(input.file_path) || str(input.path);
      const offset = input.offset;
      return path && typeof offset === "number" && offset > 0 ? `${path}:${offset}` : path;
    }
    case "Grep": {
      const pattern = str(input.pattern);
      if (!pattern) return "";
      const where = str(input.path) || str(input.glob);
      return where ? `"${pattern}" ${where}` : `"${pattern}"`;
    }
    case "Glob": {
      const pattern = str(input.pattern);
      const where = str(input.path);
      return where && pattern ? `${pattern} ${where}` : pattern;
    }
    case "Edit":
    case "MultiEdit":
    case "Write":
      return str(input.file_path);
    case "NotebookEdit":
      return str(input.notebook_path);
    case "WebFetch":
      return str(input.url);
    case "WebSearch":
      return str(input.query);
    default:
      return firstLine(extractToolSummary(toolName, JSON.stringify(input)));
  }
}

/**
 * A tool call as tool plus target: `Read · src/agent/session.rs:214`,
 * `Grep · "rounds" src/factory/`. The target comes from the tool input,
 * relative to the worktree, one line, truncated.
 */
export function formatAgentAction(
  toolName: string,
  input: unknown,
  worktreePath?: string | null,
): AgentAction {
  const target = relativizePath(rawTarget(toolName, inputObject(input)), worktreePath);
  return { tool: toolName, target: truncateText(target) };
}

/** `Tool · target`, or just the tool when there is no target. */
export function agentActionText(action: AgentAction): string {
  return action.target ? `${action.tool} · ${action.target}` : action.tool;
}

/** First non-empty line of an agent's result, without markdown emphasis
 *  markers, for the one-line "finished" summary. */
export function resultFirstLine(text: string | null | undefined, max = 140): string {
  const line = firstLine(text ?? "")
    .replace(/^#+\s+/, "")
    .replace(/^[-*]\s+/, "")
    .replace(/\*\*|__|`/g, "");
  return truncateText(line, max);
}
