/**
 * The Claude Code models a new task can start on. The host's `list_models`
 * returns the built-in backend with an empty list, because its models live
 * in the desktop's TypeScript registry (`src/ui/src/components/chat/
 * modelRegistry.ts`), which the phone bundle cannot import. This is the
 * minimum mirrored from it: the current (non-legacy) ids and labels, no
 * context sizes and no effort levels. `claudeModels.drift.test.ts` fails when
 * the registry changes one of these.
 */
export const CLAUDE_CODE_BACKEND_ID = "anthropic";

export const CLAUDE_CODE_MODELS: readonly { id: string; label: string }[] = [
  { id: "opus", label: "Opus 5.5" },
  { id: "sonnet", label: "Sonnet 5" },
  { id: "haiku", label: "Haiku 4.5" },
  { id: "claude-fable-5-2", label: "Fable 5.2" },
];
