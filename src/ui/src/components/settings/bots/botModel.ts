// Pure helpers behind Settings, "Bots".
import type { PromptSource, RecipeAgent } from "../../../types/factory";
import type { Bot, BotIssue, BotPermission, ListedBot } from "../../../types/bots";
import {
  APPEND_BUILTIN_PREFIX,
  emptyAgent,
  emptyPrompt,
  promptMode,
  type PromptMode,
} from "../../factory/recipe/recipeModel";

export const BOT_FORMAT_VERSION = 1;
export const MAX_HANDLE_CHARS = 64;
/** `DEFAULT_TIMEOUT_MINUTES` in `src/bots/model.rs`. */
export const DEFAULT_TIMEOUT_MINUTES = 20;

/** From least to most access. */
export const PERMISSIONS: readonly BotPermission[] = ["readonly", "review", "standard", "full"];
export const ANSWER_FORMATS = ["text", "findings", "plan", "worker"] as const;
/** A bot has no role to take default instructions from. */
export const INSTRUCTION_MODES: readonly PromptMode[] = ["inline", "skill", "command", "builtin"];

const rank = (p: BotPermission) => PERMISSIONS.indexOf(p);

/** Whether a level can do more than read. */
export function isRaised(permission: BotPermission): boolean {
  return rank(permission) > rank("review");
}

export function lowerOf(a: BotPermission, b: BotPermission): BotPermission {
  return rank(a) <= rank(b) ? a : b;
}

/** Whether choosing `next` has to be confirmed: it is above read-only and above what the bot already had. */
export function needsConfirmation(next: BotPermission, had: BotPermission): boolean {
  return isRaised(next) && rank(next) > rank(had);
}

export function levelsUpTo(max: BotPermission): BotPermission[] {
  return PERMISSIONS.filter((p) => rank(p) <= rank(max));
}

export const handleKey = (handle: string) => handle.toLowerCase();

export function isValidHandle(handle: string): boolean {
  return handle.length <= MAX_HANDLE_CHARS && /^[A-Za-z0-9][A-Za-z0-9-]*$/.test(handle);
}

export function newBot(): Bot {
  return {
    format_version: BOT_FORMAT_VERSION,
    handle: "",
    name: "",
    picture: null,
    purpose: "",
    instructions: { ...emptyPrompt(), inline: "" },
    agent: emptyAgent(),
    fallback: [],
    permission: "review",
    answer_format: "text",
    timeout_minutes: null,
  };
}

/** `prompt` is dropped: an agent's own prompt makes a bot invalid, and the form has no field for it. */
const plainAgent = ({ backend_id, model, effort }: RecipeAgent): RecipeAgent => ({ backend_id, model, effort });

/** A stored bot as the form edits it. */
export function draftOf(bot: Bot): Bot {
  return {
    ...bot,
    instructions:
      promptMode(bot.instructions) === "default" ? { ...bot.instructions, inline: "" } : { ...bot.instructions },
    agent: plainAgent(bot.agent),
    fallback: bot.fallback.map(plainAgent),
  };
}

/** `base`, or the first free `base-copy`, `base-copy-2`, … */
export function copyHandle(base: string, taken: readonly string[]): string {
  const used = new Set(taken.map(handleKey));
  const stem = isValidHandle(base) ? base : "bot";
  for (let n = 1; ; n += 1) {
    const suffix = n === 1 ? "-copy" : `-copy-${n}`;
    const handle = stem.slice(0, MAX_HANDLE_CHARS - suffix.length) + suffix;
    if (!used.has(handleKey(handle))) return handle;
  }
}

/**
 * An editable copy. A repository chose its bot's access, not the owner, and
 * an app bot needs no approval, so that copy starts at read-only review.
 */
export function duplicateOf(listed: ListedBot & { bot: Bot }, name: string, taken: readonly string[]): Bot {
  const draft = draftOf(listed.bot);
  return {
    ...draft,
    handle: copyHandle(draft.handle, taken),
    name,
    permission: listed.source === "repository" ? lowerOf(draft.permission, "review") : draft.permission,
  };
}

/** The bot to send: blank optional parts become unset. */
export function toSave(draft: Bot): Bot {
  const picture = draft.picture;
  const text = picture ? ("icon" in picture ? picture.icon : picture.emoji).trim() : "";
  return {
    ...draft,
    handle: draft.handle.trim(),
    name: draft.name.trim(),
    purpose: draft.purpose.trim(),
    picture: !picture || text === "" ? null : "icon" in picture ? { icon: text } : { emoji: text },
  };
}

/** Every source a prompt names, the one in use first. */
export function promptParts(p: PromptSource): { kind: Exclude<PromptMode, "default"> | "append"; text: string }[] {
  const parts = [
    { kind: "inline" as const, text: p.inline },
    { kind: "skill" as const, text: p.skill },
    { kind: "command" as const, text: p.command },
    { kind: "builtin" as const, text: p.builtin },
    { kind: "append" as const, text: p.append },
  ];
  return parts.flatMap(({ kind, text }) => (text?.trim() ? [{ kind, text }] : []));
}

function builtinNames(p: PromptSource): string[] {
  const names: string[] = [];
  if (p.builtin?.trim()) names.push(p.builtin);
  const append = p.append?.trim();
  if (append?.startsWith(APPEND_BUILTIN_PREFIX)) names.push(append.slice(APPEND_BUILTIN_PREFIX.length).trim());
  return names;
}

/** What stops a save, by the field it concerns. */
export type DraftProblem =
  | { field: "handle"; problem: "invalid" | "taken" }
  | { field: "instructions"; problem: "missing" }
  | { field: "instructions"; problem: "unknown_builtin"; name: string }
  | { field: "access"; problem: "unconfirmed" }
  | { field: "timeout"; problem: "zero" };

/**
 * The checks of `model::validate`, made here because a rejected save carries
 * only a message, not which field it is about. In form order.
 * `otherHandles` are the owner's other bots; `builtins` is empty when the
 * built-in briefs could not be listed, which skips that check.
 */
export function draftProblems(
  bot: Bot,
  opts: { otherHandles: readonly string[]; builtins: readonly string[]; accessConfirmed: boolean },
): DraftProblem[] {
  const out: DraftProblem[] = [];
  if (!isValidHandle(bot.handle)) out.push({ field: "handle", problem: "invalid" });
  else if (opts.otherHandles.some((h) => handleKey(h) === handleKey(bot.handle))) {
    out.push({ field: "handle", problem: "taken" });
  }
  if (promptParts(bot.instructions).every((p) => p.kind === "append")) {
    out.push({ field: "instructions", problem: "missing" });
  }
  if (opts.builtins.length > 0) {
    for (const name of builtinNames(bot.instructions)) {
      if (!opts.builtins.includes(name)) out.push({ field: "instructions", problem: "unknown_builtin", name });
    }
  }
  if (!opts.accessConfirmed) out.push({ field: "access", problem: "unconfirmed" });
  if (bot.timeout_minutes === 0) out.push({ field: "timeout", problem: "zero" });
  return out;
}

/** The slash-command warnings for the main agent (`null`) or a fallback. */
export function commandWarning(warnings: readonly BotIssue[], fallback: number | null): string | null {
  for (const w of warnings) {
    if (w.issue === "command_prompt_not_native" && (w.fallback ?? null) === fallback) return w.name;
  }
  return null;
}

/**
 * Whether Edit and Delete would reach this bot. They go by handle and act on
 * the first match, so on a later duplicate they would change the other bot.
 */
export function canChange(listed: ListedBot): boolean {
  return (
    listed.source === "app" && listed.handle !== "" && !listed.issues.some((i) => i.issue === "duplicate_handle")
  );
}

export const hasBot = (listed: ListedBot): listed is ListedBot & { bot: Bot } => listed.bot !== null;
