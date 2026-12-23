import type { TFunction } from "i18next";
import type { BotIssue } from "../../../types/bots";
import { MAX_HANDLE_CHARS, type DraftProblem } from "./botModel";

type T = TFunction<"settings">;

/** One localized line for what makes a stored bot unusable. */
export function botIssueText(issue: BotIssue, t: T): string {
  switch (issue.issue) {
    case "malformed":
      return t("bots_issue_malformed", { message: issue.message });
    case "unsupported_format_version":
      return t("bots_issue_format_version", { version: issue.version });
    case "invalid_handle":
      return t("bots_error_handle_invalid", { max: MAX_HANDLE_CHARS });
    case "duplicate_handle":
      return t("bots_issue_duplicate_handle", { handle: issue.handle });
    case "no_instructions":
      return t("bots_error_instructions_missing");
    case "unknown_builtin":
      return t("bots_error_unknown_builtin", { name: issue.name });
    case "instructions_missing":
      return t("bots_issue_instructions_missing", { name: issue.name });
    case "instructions_unreadable":
      return t("bots_issue_instructions_unreadable", {
        name: issue.name,
        message: issue.message,
      });
    case "zero_timeout":
      return t("bots_error_timeout_zero");
    case "prompt_on_agent":
      return t("bots_issue_prompt_on_agent");
    case "command_prompt_not_native":
      return t("bots_warning_command", { name: issue.name });
    default:
      return t("bots_issue_unknown", { issue: String((issue as { issue?: unknown }).issue ?? "") });
  }
}

export function draftProblemText(p: DraftProblem, t: T): string {
  switch (p.problem) {
    case "invalid":
      return t("bots_error_handle_invalid", { max: MAX_HANDLE_CHARS });
    case "taken":
      return t("bots_error_handle_taken");
    case "missing":
      return t("bots_error_instructions_missing");
    case "unknown_builtin":
      return t("bots_error_unknown_builtin", { name: p.name });
    case "unconfirmed":
      return t("bots_error_access_unconfirmed");
    case "zero":
      return t("bots_error_timeout_zero");
  }
}
