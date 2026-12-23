import type { ReviewModelSetting } from "../../../services/tauri/reviewSettings";
import type { SearchableSelectOption } from "../SearchableSelect";
import type { Model } from "../../chat/modelRegistry";

/** Reviews can't run on an ACP agent, which can't be held to read-only. */
const ACP_HARNESSES = new Set(["acp", "antigravity_acp"]);

// Curated Claude models carry no provider. Sending "anthropic" for them keeps
// the model alone from resolving to another backend.
const providerOf = (model: Model) => model.providerId ?? "anthropic";
const valueOf = (model: Model) => `${providerOf(model)}/${model.id}`;
const labelOf = (model: Model) =>
  model.providerLabel ? `${model.providerLabel} / ${model.label}` : model.label;

export function reviewModelOptions(
  registry: readonly Model[],
  disable1mContext: boolean,
): SearchableSelectOption[] {
  return registry
    .filter((m) => !ACP_HARNESSES.has(m.runtimeHarness ?? ""))
    .filter((m) => !disable1mContext || m.contextWindowTokens < 1_000_000)
    .map((m) => ({ value: valueOf(m), label: labelOf(m) }));
}

/** The picker's view of a stored model; `label` is null when unlisted. */
export function storedReviewModel(
  registry: readonly Model[],
  { model, backend_id }: ReviewModelSetting,
): { value: string; model: string; label: string | null } | null {
  if (!model) return null;
  const entry = registry.find(
    (m) => m.id === model && (!backend_id || providerOf(m) === backend_id),
  );
  return entry
    ? { value: valueOf(entry), model, label: labelOf(entry) }
    : { value: `${backend_id ?? ""}/${model}`, model, label: null };
}

/** `null` for the "Default" row and for a value the registry doesn't list. */
export function decodeReviewModel(
  registry: readonly Model[],
  value: string,
): { model: string; backendId: string } | null {
  const entry = registry.find((m) => valueOf(m) === value);
  return entry ? { model: entry.id, backendId: providerOf(entry) } : null;
}
