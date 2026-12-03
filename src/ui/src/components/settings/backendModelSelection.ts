import type { AgentBackendConfig, AgentBackendModel } from "../../services/tauri";

/**
 * Backends whose card shows the model checklist: choose which models reach
 * the chat model picker, and add model ids by hand. Only the OpenAI API
 * card: pointed at an OpenAI-compatible endpoint it can report hundreds of
 * models from many vendors, or leave some out of `/v1/models` altogether.
 * The other discovery backends report short, curated lists.
 */
export function supportsModelCuration(backend: AgentBackendConfig): boolean {
  return backend.kind === "openai_api";
}

export interface BackendModelRow {
  id: string;
  label: string;
  /** Typed in by the user rather than reported by the endpoint. */
  custom: boolean;
  /** The card's default model. Always listed, so its box can't be cleared. */
  isDefault: boolean;
  /** Listed in the chat model picker. */
  selected: boolean;
  /** Set only when the endpoint reported a window that differs from the
   *  card's default — an identical number on every row is just noise. */
  contextWindowTokens: number | null;
}

/**
 * One row per model the card knows about: custom ids first (there are few,
 * and a just-added one should be visible without scrolling), then the
 * endpoint's models in the order it reported them. The order never depends
 * on what is checked, so rows don't jump while the user clicks through.
 */
export function backendModelRows(backend: AgentBackendConfig): BackendModelRow[] {
  const hidden = new Set(backend.hidden_models ?? []);
  const seen = new Set<string>();
  const rows: BackendModelRow[] = [];
  const push = (model: AgentBackendModel, custom: boolean) => {
    if (!model.id || seen.has(model.id)) return;
    seen.add(model.id);
    const isDefault = model.id === backend.default_model;
    rows.push({
      id: model.id,
      label: model.label || model.id,
      custom,
      isDefault,
      selected: isDefault || !hidden.has(model.id),
      contextWindowTokens:
        !custom && model.context_window_tokens !== backend.context_window_default
          ? model.context_window_tokens
          : null,
    });
  };
  const discoveredIds = new Set(backend.discovered_models.map((model) => model.id));
  for (const model of backend.manual_models) {
    if (!discoveredIds.has(model.id)) push(model, true);
  }
  for (const model of backend.discovered_models) push(model, false);
  return rows;
}

/** Rows matching `query` (case-insensitive, on id or label), optionally
 *  narrowed to the checked ones. */
export function filterModelRows(
  rows: readonly BackendModelRow[],
  query: string,
  selectedOnly: boolean,
): BackendModelRow[] {
  const needle = query.trim().toLowerCase();
  return rows.filter(
    (row) =>
      (!selectedOnly || row.selected) &&
      (!needle || `${row.id} ${row.label}`.toLowerCase().includes(needle)),
  );
}

/**
 * The `hidden_models` list after checking (`selected: true`) or unchecking
 * `ids`. The default model is never hidden: the picker lists it regardless,
 * so recording it would only make its box lie.
 */
export function setModelsSelected(
  backend: AgentBackendConfig,
  ids: readonly string[],
  selected: boolean,
): string[] {
  const target = new Set(ids);
  const hidden = backend.hidden_models ?? [];
  if (selected) return hidden.filter((id) => !target.has(id));
  const next = [...hidden];
  const already = new Set(hidden);
  for (const id of ids) {
    if (id === backend.default_model || already.has(id)) continue;
    already.add(id);
    next.push(id);
  }
  return next;
}

/** Split a comma- or newline-separated list of model ids, dropping blanks
 *  and repeats while keeping first-seen order. */
export function parseModelIdList(text: string): string[] {
  const seen = new Set<string>();
  const ids: string[] = [];
  for (const part of text.split(/[,\n]/)) {
    const id = part.trim();
    if (!id || seen.has(id)) continue;
    seen.add(id);
    ids.push(id);
  }
  return ids;
}

type CustomModelPatch = Pick<
  AgentBackendConfig,
  "manual_models" | "hidden_models" | "default_model"
>;

/**
 * Add the ids in `text` as custom models. An id the card already knows
 * (reported by the endpoint, or added before) is not duplicated, but it is
 * checked: typing it is an unambiguous request to have it in the picker.
 */
export function addCustomModels(
  backend: AgentBackendConfig,
  text: string,
): CustomModelPatch {
  const ids = parseModelIdList(text);
  const known = new Set(
    [...backend.discovered_models, ...backend.manual_models].map((model) => model.id),
  );
  const added: AgentBackendModel[] = ids
    .filter((id) => !known.has(id))
    .map((id) => ({
      id,
      label: id,
      context_window_tokens: backend.context_window_default,
      discovered: false,
    }));
  return {
    manual_models: [...backend.manual_models, ...added],
    hidden_models: setModelsSelected(backend, ids, true),
    default_model: backend.default_model,
  };
}

/** Remove a custom model, along with any trace of it in the card's state. */
export function removeCustomModel(
  backend: AgentBackendConfig,
  id: string,
): CustomModelPatch {
  return {
    manual_models: backend.manual_models.filter((model) => model.id !== id),
    hidden_models: (backend.hidden_models ?? []).filter((hidden) => hidden !== id),
    default_model: backend.default_model === id ? null : backend.default_model,
  };
}

/** Compact context-window label: `128K`, `1M`, `1.05M`. */
export function formatContextWindow(tokens: number): string {
  if (tokens >= 1_000_000) {
    return `${Number((tokens / 1_000_000).toFixed(2))}M`;
  }
  return `${Math.round(tokens / 1000)}K`;
}
