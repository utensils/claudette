// Mirrors `src/bots/` and the bot commands in `src-tauri/src/commands/bots.rs`.
import type { PromptSource, RecipeAgent } from "./factory";

/** From least to most access. */
export type BotPermission = "readonly" | "review" | "standard" | "full";

export type AnswerFormat = "findings" | "worker" | "plan" | "text";

/** An icon is a kebab-case lucide name, as for a repository. */
export type BotPicture = { icon: string } | { emoji: string };

export interface Bot {
  format_version: number;
  handle: string;
  name: string;
  picture: BotPicture | null;
  purpose: string;
  instructions: PromptSource;
  agent: RecipeAgent;
  fallback: RecipeAgent[];
  /** For a repository bot, only what it asks for. */
  permission: BotPermission;
  answer_format: AnswerFormat;
  timeout_minutes: number | null;
}

export type BotIssue =
  | { issue: "malformed"; message: string }
  | { issue: "unsupported_format_version"; version: number }
  | { issue: "invalid_handle"; handle: string }
  | { issue: "duplicate_handle"; handle: string }
  | { issue: "no_instructions" }
  | { issue: "unknown_builtin"; name: string }
  | { issue: "instructions_missing"; name: string }
  | { issue: "instructions_unreadable"; name: string; message: string }
  | { issue: "zero_timeout" }
  | { issue: "prompt_on_agent" }
  /** A warning. `fallback` is a 0-based position; absent for the main agent. */
  | { issue: "command_prompt_not_native"; fallback?: number; name: string };

export type BotSource = "app" | "builtin" | "repository";

export type ApprovalStatus = "not_needed" | "needed" | "outdated" | "approved";

export interface ListedBot {
  source: BotSource;
  /** Empty when the stored handle could not be read. */
  handle: string;
  /** Null when the stored value could not be read as a bot. */
  bot: Bot | null;
  /** What makes the bot unusable; empty for a usable one. */
  issues: BotIssue[];
  /** The source whose bot answers to this handle instead. */
  shadowed_by: BotSource | null;
  /**
   * Why a built-in does not run in this repository: its bots cannot be read, or
   * an approval is left of its own bot with this handle, which is gone.
   */
  unavailable: "repository_unreadable" | "approval_left" | null;
  approval: ApprovalStatus;
  /** The access it runs with; null while it cannot run. */
  access: BotPermission | null;
  /** Identifies the content the owner was shown; passed back when approving. */
  fingerprint: string | null;
}

/** Whether the workspace's code may run; `unknown` when that cannot be read. */
export type WorkspaceTrust = "trusted" | "untrusted" | "unknown";

export interface BotList {
  bots: ListedBot[];
  /** Why the repository's bots could not be read. The others still list. */
  repository_problem: string | null;
  /** Null, or absent, when the list is for no workspace. */
  workspace_trust?: WorkspaceTrust | null;
}

export interface SavedBot {
  bot: Bot;
  warnings: BotIssue[];
}
