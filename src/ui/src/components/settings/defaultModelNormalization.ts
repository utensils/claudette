import { isEffortSupported, isFastSupported } from "../chat/modelCapabilities";
import type { Model } from "../chat/modelRegistry";
import { normalizeReasoningLevel, reasoningVariantForModel } from "../chat/reasoningControls";

export interface ModelDependentDefaults {
  effort: string;
  fastMode: boolean;
}

/**
 * The default effort and fast mode that still make sense once the default
 * model becomes `model`. Used by the New chat defaults page when the picker
 * changes and by the registry reset, so both leave the same values behind.
 *
 * `match` is the model's registry entry when known; without one the curated
 * Claude capability tables decide.
 */
export function normalizeDefaultsForModel(
  model: string,
  match: Pick<Model, "supportsFastMode" | "supportsEffort" | "providerId" | "providerKind"> | undefined,
  current: ModelDependentDefaults,
): ModelDependentDefaults {
  const fastMode = current.fastMode && !(match?.supportsFastMode ?? isFastSupported(model)) ? false : current.fastMode;
  const effort = !(match?.supportsEffort ?? isEffortSupported(model))
    ? "auto"
    : normalizeReasoningLevel(current.effort, model, reasoningVariantForModel(match));
  return { effort, fastMode };
}
