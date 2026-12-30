/**
 * The Claude Code models a new task can start on. The host's `list_models`
 * returns the built-in backend with an empty list, because its models live
 * in the desktop's TypeScript registry (`src/ui/src/components/chat/
 * modelRegistry.ts`), which the phone bundle cannot import. This is the
 * minimum mirrored from it: the current (non-legacy) ids and labels, no
 * context sizes and no effort levels. `claudeModels.drift.test.ts` fails when
 * the registry changes one of these.
 */
import type { ModelList } from "./provisional";

export const CLAUDE_CODE_BACKEND_ID = "anthropic";

export const CLAUDE_CODE_MODELS: readonly { id: string; label: string }[] = [
  { id: "opus", label: "Opus 5.6" },
  { id: "sonnet", label: "Sonnet 5.6" },
  { id: "haiku", label: "Haiku 5.5" },
  { id: "claude-fable-5-2", label: "Fable 5.2" },
];

/** One pickable model, in the order and with the label both New task and the chat show. */
export interface ModelChoice {
  /** `"<backend id>/<model id>"`. */
  id: string;
  label: string;
  backend_id: string;
  model: string;
}

/**
 * Every model a chat can start on, flattened from the host's `list_models`
 * result: one entry per backend and model, in the host's backend order, with
 * the built-in Claude Code backend filled in from {@link CLAUDE_CODE_MODELS}
 * when the host lists none for it. The label is the model name, followed by
 * ` · <backend>` when the host offers more than one backend. New task and the
 * chat's model sheet both build their list with this, so they cannot differ.
 */
export function modelChoices(list: ModelList): ModelChoice[] {
  const several = list.backends.length > 1;
  return list.backends.flatMap((b) => {
    const entries = b.id === CLAUDE_CODE_BACKEND_ID && b.models.length === 0 ? CLAUDE_CODE_MODELS : b.models;
    return entries.map((m) => ({
      id: `${b.id}/${m.id}`,
      label: several ? `${m.label} · ${b.label}` : m.label,
      backend_id: b.id,
      model: m.id,
    }));
  });
}
