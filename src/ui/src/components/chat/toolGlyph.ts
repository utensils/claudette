import type { IconName } from "../ui";

/** The glyph for each kind of tool call, by what the call does. Tools that
 *  do the same job share one glyph, whichever harness names them. */
const TOOL_GLYPHS: Record<string, IconName> = {
  Read: "file-text",
  NotebookRead: "file-text",
  Glob: "search",
  Grep: "search",
  LS: "search",
  ToolSearch: "search",
  Edit: "file-edit",
  MultiEdit: "file-edit",
  NotebookEdit: "file-edit",
  apply_patch: "file-edit",
  Write: "file-new",
  Bash: "terminal",
  BashOutput: "terminal",
  KillShell: "terminal",
  shell: "terminal",
  exec_command: "terminal",
  WebSearch: "web",
  WebFetch: "web",
  search_web: "web",
  Agent: "sub-agent",
  Task: "sub-agent",
  invoke_subagent: "sub-agent",
  Skill: "skill",
  Workflow: "workflow",
  run_workflow: "workflow",
  TodoWrite: "lines",
  update_steps: "lines",
  AskUserQuestion: "help",
  ask_question: "help",
  ExitPlanMode: "docs",
  read_file: "file-text",
  write_file: "file-new",
  edit_file: "file-edit",
  run_command: "terminal",
};

/** The muted glyph at the start of a tool-call row. MCP tools share the
 *  connector glyph; anything unknown gets the generic `tools`. */
export function toolGlyphName(toolName: string): IconName {
  if (toolName.startsWith("mcp__") || /^mcp_[^_]+_.+/.test(toolName)) {
    return "connector";
  }
  return TOOL_GLYPHS[toolName] ?? "tools";
}
