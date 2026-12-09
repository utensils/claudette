/**
 * The answer the old screens sent for a question the user dismissed, so the
 * agent is never left waiting on a prompt nobody will answer. Kept as it was:
 * the host builds the tool result from it.
 */
export const DISMISS_REASON = "User dismissed the prompt without responding.";
export const DISMISSED_ANSWERS: Record<string, string> = { __dismissed: DISMISS_REASON };
