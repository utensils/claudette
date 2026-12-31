import type { ClaudeModelAccess } from "../../services/tauri/claudeAccounts";
import { subagentModelLabel } from "../../utils/subagentModel";

/** What each nickname row runs. Mirrors `PINNED_MODEL_ALIASES` in
 *  `src/agent/model_aliases.rs`. */
const NICKNAME_MODELS: Readonly<Record<string, string>> = {
  opus: "claude-opus-5-6",
  sonnet: "claude-sonnet-5-6",
  haiku: "claude-haiku-5-5",
};

/** Nickname, `[1m]` variant or dated snapshot to the plain model id. */
function plainModelId(id: string): string {
  const bare = id.replace(/\[[^\]]*\]$/, "");
  return (NICKNAME_MODELS[bare] ?? bare).replace(/-\d{8}$/, "");
}

/** Anthropic's badge for a Claude Code model, or `null` when it has none or
 *  none is known. */
export function modelAccessBadge(
  modelId: string,
  access: ClaudeModelAccess | undefined,
): string | null {
  if (!access) return null;
  const wanted = plainModelId(modelId);
  const hit = Object.entries(access.badges).find(([id]) => plainModelId(id) === wanted);
  return hit?.[1] ?? null;
}

/** The part of a badge that fits the model pill: `CVP: Defense Access` is
 *  `CVP`. A badge without a colon is shown whole. */
export function shortAccessBadge(badge: string): string {
  return badge.split(":", 1)[0].trim() || badge;
}

/** Badges with the names of the models that carry them, for Settings. */
export function accessBadgeGroups(
  access: ClaudeModelAccess,
): { badge: string; models: string[] }[] {
  const groups = new Map<string, string[]>();
  for (const [id, badge] of Object.entries(access.badges)) {
    groups.set(badge, [...(groups.get(badge) ?? []), subagentModelLabel(id)]);
  }
  return [...groups].map(([badge, models]) => ({ badge, models }));
}
