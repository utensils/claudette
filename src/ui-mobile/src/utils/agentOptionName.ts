import { revealHidden } from "./revealInvisible";

/** Longest name of an agent's option shown on a button, in characters. */
export const MAX_OPTION_NAME = 80;

/**
 * The name an agent gave one of its permission options, for a button: one
 * line, with hidden characters shown, and cut when long. Empty when nothing of
 * it would show.
 */
export function agentOptionName(name: string | null | undefined): string {
  const text = revealHidden(name ?? "").replace(/\s+/g, " ").trim();
  const shows = text.replace(/\u27e8U\+[0-9A-F]+\u27e9/g, "").replace(/[\s\u2800]/g, "");
  if (!shows) return "";
  const chars = [...text];
  return chars.length > MAX_OPTION_NAME ? `${chars.slice(0, MAX_OPTION_NAME - 1).join("")}…` : text;
}

/**
 * The label of an option that can cover later requests too: what it grants in
 * our words, `ours`, before the agent's name for it, which may say anything
 * (D103).
 */
export function lastingOptionLabel(ours: string, name: string | null | undefined): string {
  const theirs = agentOptionName(name);
  return theirs && theirs.toLowerCase() !== ours.toLowerCase() ? `${ours}: ${theirs}` : ours;
}
