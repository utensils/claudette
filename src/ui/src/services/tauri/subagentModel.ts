import { invoke } from "@tauri-apps/api/core";
import { viaSession } from "./remoteRouting";

/** Mirrors `ResolvedSubagentModel` in `src/agent/subagent_model.rs`. */
export interface ResolvedSubagentModel {
  model: string;
  source: "input" | "definition" | "parent" | "provider";
}

/** Which model a Claude subagent was asked to run on, and which rule chose
 *  it: the Agent tool input, the agent definition's frontmatter (project,
 *  user or plugin agents, read on the session's host), then the parent model.
 *  `null` when nothing names a model. */
export function resolveSubagentModel(args: {
  chatSessionId: string;
  subagentType: string | null;
  inputModel: string | null;
  parentModel: string | null;
}): Promise<ResolvedSubagentModel | null> {
  return viaSession(
    args.chatSessionId,
    "resolve_subagent_model",
    {
      subagent_type: args.subagentType,
      input_model: args.inputModel,
      parent_model: args.parentModel,
    },
    () => invoke("resolve_subagent_model", args),
  );
}
