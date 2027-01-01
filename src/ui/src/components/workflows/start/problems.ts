// What each reason not to start offers to do about it. The words are
// `problem.<code>` in the `workflows` namespace.
import type { TFunction } from "i18next";
import type { WorkflowStartProblem, WorkflowStartProblemCode } from "../../../types/workflowRuns";
import { revealHidden } from "../../../utils/revealInvisible";

export type ProblemFix =
  | "open_workspace"
  | "new_workspace"
  | "open_run"
  | "new_chat"
  | "reload"
  | "open_workflow"
  | "approve_commands"
  | "reset_command"
  | "create_bot"
  | "bot_settings"
  | "plugin_settings";

/** An empty list: the message itself says why there is nothing to press. */
export const FIXES = {
  workspace_not_found: [],
  repository_not_found: [],
  no_commit: [],
  workflow_id_twice: ["reload"],
  workspace_unavailable: [],
  workspace_not_trusted: ["open_workspace"],
  // Trust that could not be read has no button to grant it.
  workspace_trust_unknown: ["new_workspace"],
  review_workspace: [],
  uncommitted_changes: ["open_workspace"],
  changes_unknown: ["open_workspace"],
  workflow_run_active: ["open_run"],
  chat_not_found: ["new_chat"],
  chat_closed: ["new_chat"],
  chat_of_bot: ["new_chat"],
  workflow_not_found: ["reload"],
  workflow_changed: ["reload"],
  workflow_invalid: ["open_workflow"],
  commands_need_approval: ["approve_commands"],
  command_not_replaceable: ["reset_command"],
  command_empty: ["reset_command"],
  step_not_supported: [],
  bot_unknown: ["create_bot", "open_workflow"],
  bot_invalid: ["bot_settings"],
  bot_needs_approval: ["bot_settings"],
  bot_approval_outdated: ["bot_settings"],
  bot_approved_gone: ["bot_settings"],
  bots_unreadable: ["bot_settings"],
  bot_instructions: ["bot_settings"],
  bot_agent_unavailable: ["bot_settings"],
  bot_cannot_edit: ["bot_settings", "open_workflow"],
  plugin_missing: ["plugin_settings"],
  no_bot_to_choose: ["bot_settings"],
  no_remote: [],
  base_on_other_remote: [],
  several_push_urls: [],
  protected_branch: ["new_workspace"],
  no_provider: ["plugin_settings"],
  provider_cannot: ["plugin_settings"],
  provider_tool_missing: [],
  provider_not_signed_in: [],
} as const satisfies Record<WorkflowStartProblemCode, readonly ProblemFix[]>;

const known = (code: string): code is WorkflowStartProblemCode => Object.hasOwn(FIXES, code);

export const fixesFor = (problem: WorkflowStartProblem): readonly ProblemFix[] =>
  known(problem.code) ? FIXES[problem.code] : [];

/** The app's own message for a code it does not know. */
export function problemText(
  t: TFunction<"workflows">,
  problem: WorkflowStartProblem,
  stepName: (id: string) => string,
): string {
  if (!known(problem.code)) return revealHidden(problem.message);
  return t(`problem.${problem.code}`, {
    bot: revealHidden(problem.bot ?? ""),
    step: problem.step === null ? "" : revealHidden(stepName(problem.step)),
    // Only some messages show it: it names what is wrong with a file.
    detail: revealHidden(problem.message),
  });
}
