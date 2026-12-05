import { findModelInRegistry, type Model } from "./modelRegistry";

/**
 * The muted model label a chat tab shows next to its name: the registry
 * label for the session's selected model and provider, or null while the
 * selection hasn't loaded (or names a model the registry no longer has),
 * so the tab never shows a raw id or a guess.
 */
export function sessionTabModelLabel(
  registry: readonly Model[],
  model: string | undefined,
  provider: string | undefined,
): string | null {
  if (!model) return null;
  return findModelInRegistry(registry, model, provider)?.label ?? null;
}
