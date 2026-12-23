import type { BotRef } from "../bots/botMessage";

export type ComposerMode = "prompt" | "shell";

/** What the composer holds: the text, and the bots it is for. */
export interface ComposerDraft {
  mode: ComposerMode;
  text: string;
  /** Empty when the text is for the chat's agent. */
  bots: readonly BotRef[];
}

/** A draft as one string: a shell command starts with `!`. */
export function serializeComposerDraft({ mode, text }: Pick<ComposerDraft, "mode" | "text">): string {
  return mode === "shell" ? `!${text}` : text;
}

/** The draft of a saved string. Text for bots is never a shell command, nor is
 *  text saved as a prompt, such as `!…` whose bot pill was removed. */
export function parseComposerDraft(
  value: string,
  bots: readonly BotRef[],
  savedAs?: ComposerMode,
): ComposerDraft {
  return bots.length === 0 && savedAs !== "prompt" && value.startsWith("!")
    ? { mode: "shell", text: value.slice(1), bots }
    : { mode: "prompt", text: value, bots };
}
