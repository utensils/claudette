import type { ModelCyberAccess } from "../../services/tauri/agentBackends";

/**
 * Model registry — the canonical list of models the UI exposes.
 *
 * Lives in a non-React module so logic that only needs the metadata
 * (slash command validation, toolbar state normalization) can import it
 * without dragging in component CSS or React deps.
 */
export type Model = {
  readonly id: string;
  readonly label: string;
  readonly group: string;
  readonly extraUsage: boolean;
  /** Demoted out of the primary list: Claude Code models hidden behind
   *  the global "More" disclosure. */
  readonly legacy?: boolean;
  /** Anthropic serves this model only to accounts it has verified; anyone
   *  else's turn fails with "you may not have access to it". The picker
   *  says so up front instead of hiding the row, because Claude Code
   *  leaves these models out of its own list even for verified accounts. */
  readonly limitedAccess?: boolean;
  readonly providerId?: string;
  readonly providerLabel?: string;
  readonly providerKind?: string;
  readonly providerQualifiedId?: string;
  /** Effective harness the resolver will pick for this model's backend
   *  at send time. Not set for Claude Code curated models (which are
   *  always `claude_code` — use `getHarnessForModel` if you need the
   *  resolved value with that fallback applied). Populated for every
   *  backend-injected entry so the chat model-switch path can detect
   *  same- vs cross-harness changes uniformly. Possible values:
   *  `"claude_code"`, `"codex_app_server"`. */
  readonly runtimeHarness?: string;
  readonly supportsThinking?: boolean;
  readonly supportsEffort?: boolean;
  readonly supportsFastMode?: boolean;
  /** Access programs (Daybreak) Codex offers for the model. */
  readonly cyberAccess?: ModelCyberAccess;
  /** Maximum total tokens this model can hold across input + cache + output.
   *  Used by the context meter (SegmentedMeter) to compute utilization as a percentage. */
  readonly contextWindowTokens: number;
};

export function is1mContextModel(modelId: string): boolean {
  const entry = MODELS.find((m) => m.id === modelId);
  return entry ? entry.contextWindowTokens >= 1_000_000 : false;
}

const NON_1M_FALLBACKS: Record<string, string> = {
  // Only opt-in `[1m]` entries have a separate 200K model ID.
  "claude-fable-5[1m]": "claude-fable-5",
  "claude-opus-4-8[1m]": "claude-opus-4-8",
  "claude-opus-4-7[1m]": "claude-opus-4-7",
  "claude-sonnet-4-6[1m]": "claude-sonnet-4-6",
  "claude-opus-4-6[1m]": "claude-opus-4-6",
};

export function get1mFallback(modelId: string): string {
  return NON_1M_FALLBACKS[modelId] ?? modelId;
}

export const MODELS: readonly Model[] = [
  // 1M context billing per Anthropic's Claude Code docs (Model configuration → Extended context):
  //   Max/Team/Enterprise → legacy Opus 4.8 1M is included with subscription; legacy Sonnet 4.6 1M is extra usage.
  //   Pro                → both legacy Opus 4.8 1M and legacy Sonnet 4.6 1M are extra usage.
  // The `extraUsage` flag tracks subscription-quota inclusion, not per-token API price.
  // We optimize for Max/Team/Enterprise (Claudette's primary audience), so only legacy
  // Sonnet 4.6 1M carries the indicator; Pro users selecting legacy Opus 4.8 1M see no
  // warning even though it counts against their extra-usage allotment.
  // `opus`, `sonnet` and `haiku` are Claude Code nicknames. Left alone, the installed CLI
  // picks the version (2.1.346 resolves `opus` to Opus 5.5), so on the Anthropic path
  // Claudette pins each nickname to a concrete id through `ANTHROPIC_DEFAULT_*_MODEL`
  // (`src/agent/model_aliases.rs`). That also covers Agent-tool subagents, which can only
  // name a nickname. Keep these labels in step with `PINNED_MODEL_ALIASES` there.
  { id: "opus", label: "Opus 5.6", group: "Claude Code", extraUsage: false, contextWindowTokens: 1_000_000 },
  { id: "sonnet", label: "Sonnet 5.6", group: "Claude Code", extraUsage: false, contextWindowTokens: 1_000_000 },
  { id: "haiku", label: "Haiku 5.5", group: "Claude Code", extraUsage: false, contextWindowTokens: 1_000_000 },
  // Fable 5.2 is the current Fable — Anthropic's most capable widely released model,
  // full effort support incl. xhigh/max, and the first non-Opus model to carry fast
  // mode (GA on Fable 5.2, no beta header). Like Opus 5.5 and Fable 5.1, its 1M window
  // is the default *and* the maximum, so there is no 200K row and no `[1m]` variant to
  // select. The Fable family has no bare alias: the concrete id carries through to the
  // Claude CLI `--model` arg and passes the `claude-` prefix gate in `gateway_translate.rs`.
  { id: "claude-fable-5-2", label: "Fable 5.2", group: "Claude Code", extraUsage: false, contextWindowTokens: 1_000_000 },
  // Fable 5.1 demoted to the "More" disclosure when Fable 5.2 became the current Fable.
  // It stays natively 1M (single row, no `[1m]` variant) and keeps the effort support it
  // had; it never had fast mode, and does not gain it from Fable 5.2.
  { id: "claude-fable-5-1", label: "Fable 5.1", group: "Claude Code", extraUsage: false, legacy: true, contextWindowTokens: 1_000_000 },
  // Mythos matches the Fable release of the same number (native 1M window, same efforts;
  // fast mode from 5.2 on) but Anthropic serves it only to verified accounts, so both rows
  // sit under "More" and carry `limitedAccess`. Not older generations: see that field.
  { id: "claude-mythos-5-2", label: "Mythos 5.2", group: "Claude Code", extraUsage: false, legacy: true, limitedAccess: true, contextWindowTokens: 1_000_000 },
  { id: "claude-mythos-5-1", label: "Mythos 5.1", group: "Claude Code", extraUsage: false, legacy: true, limitedAccess: true, contextWindowTokens: 1_000_000 },
  // Fable 5 demoted to the "More" disclosure when Fable 5.1 became the current Fable.
  // Both context sizes stay pinned (Fable 5 defaults to 200K and needs the `[1m]`
  // suffix for its 1M window) so the ids survive the promotion.
  { id: "claude-fable-5", label: "Fable 5", group: "Claude Code", extraUsage: false, legacy: true, contextWindowTokens: 200_000 },
  { id: "claude-fable-5[1m]", label: "Fable 5 1M", group: "Claude Code", extraUsage: false, legacy: true, contextWindowTokens: 1_000_000 },
  { id: "claude-opus-5-5", label: "Opus 5.5", group: "Claude Code", extraUsage: false, legacy: true, contextWindowTokens: 1_000_000 },
  // Opus 5 demoted to the "More" disclosure when `opus` moved to Opus 5.5. While the alias
  // pointed at it there was no concrete row (the alias *was* Opus 5), so the pinned id is
  // added here to keep Opus 5 selectable. It stays natively 1M with no 200K variant, so a
  // single row and no `[1m]` suffix — the same shape as `claude-fable-5-1`.
  { id: "claude-opus-5", label: "Opus 5", group: "Claude Code", extraUsage: false, legacy: true, contextWindowTokens: 1_000_000 },
  // Opus 4.8 demoted to the "More" disclosure when `opus` moved to Opus 5. Both the
  // 200K default and 1M variant are pinned here (the paths the `opus` alias used to
  // resolve to for each context size) so they survive the alias move.
  { id: "claude-opus-4-8", label: "Opus 4.8", group: "Claude Code", extraUsage: false, legacy: true, contextWindowTokens: 200_000 },
  { id: "claude-opus-4-8[1m]", label: "Opus 4.8 1M", group: "Claude Code", extraUsage: false, legacy: true, contextWindowTokens: 1_000_000 },
  { id: "claude-opus-4-7", label: "Opus 4.7", group: "Claude Code", extraUsage: false, legacy: true, contextWindowTokens: 200_000 },
  { id: "claude-opus-4-7[1m]", label: "Opus 4.7 1M", group: "Claude Code", extraUsage: false, legacy: true, contextWindowTokens: 1_000_000 },
  { id: "claude-opus-4-6", label: "Opus 4.6", group: "Claude Code", extraUsage: false, legacy: true, contextWindowTokens: 200_000 },
  { id: "claude-opus-4-6[1m]", label: "Opus 4.6 1M", group: "Claude Code", extraUsage: false, legacy: true, contextWindowTokens: 1_000_000 },
  { id: "claude-opus-4-5", label: "Opus 4.5", group: "Claude Code", extraUsage: false, legacy: true, contextWindowTokens: 200_000 },
  { id: "claude-sonnet-5-5", label: "Sonnet 5.5", group: "Claude Code", extraUsage: false, legacy: true, contextWindowTokens: 1_000_000 },
  { id: "claude-sonnet-5", label: "Sonnet 5", group: "Claude Code", extraUsage: false, legacy: true, contextWindowTokens: 1_000_000 },
  // Sonnet 4.6 demoted to the "More" disclosure when `sonnet` moved to Sonnet 5.
  // The 200K id is pinned here (the path the `sonnet` alias used to resolve to)
  // so it survives the alias move; the 1M variant keeps its `extraUsage` flag.
  { id: "claude-sonnet-4-6", label: "Sonnet 4.6", group: "Claude Code", extraUsage: false, legacy: true, contextWindowTokens: 200_000 },
  { id: "claude-sonnet-4-6[1m]", label: "Sonnet 4.6 1M", group: "Claude Code", extraUsage: true, legacy: true, contextWindowTokens: 1_000_000 },
  { id: "claude-sonnet-4-5", label: "Sonnet 4.5", group: "Claude Code", extraUsage: false, legacy: true, contextWindowTokens: 200_000 },
  { id: "claude-haiku-3-5", label: "Haiku 3.5", group: "Claude Code", extraUsage: false, legacy: true, contextWindowTokens: 200_000 },
];

export interface BackendRegistryModel {
  id: string;
  label: string;
  context_window_tokens: number;
  cyber_access?: ModelCyberAccess;
}

export interface BackendRegistrySource {
  id: string;
  label: string;
  kind?: string;
  enabled: boolean;
  capabilities: {
    thinking: boolean;
    effort: boolean;
    fast_mode: boolean;
  };
  manual_models: BackendRegistryModel[];
  discovered_models: BackendRegistryModel[];
  /** The backend card's default model. Always listed, hidden or not. */
  default_model?: string | null;
  /** Model ids the user unchecked in Settings. Empty / undefined lists
   *  every model. Mirror of `AgentBackendConfig.hidden_models`. */
  hidden_models?: readonly string[];
  /** Persisted runtime override. When undefined / null, the kind's
   *  default applies. Mirror of `AgentBackendConfig.runtime_harness`. */
  runtime_harness?: string | null;
}

/** Default harness per kind. Inlined to avoid pulling `services/tauri`
 *  into this non-React module — mirrors `defaultHarnessForKind`
 *  there. Both mirrors are pinned to the canonical matrix at
 *  `src/agent_backend_matrix.json` by `harnessMatrix.test.ts`. */
export const DEFAULT_HARNESS_BY_KIND: Readonly<Record<string, string>> = {
  anthropic: "claude_code",
  custom_anthropic: "claude_code",
  codex_subscription: "claude_code",
  ollama: "claude_code",
  openai_api: "claude_code",
  custom_openai: "claude_code",
  codex_native: "codex_app_server",
  antigravity: "antigravity_acp",
  grok: "acp",
  custom_acp: "acp",
};

/** Sanctioned harnesses per kind. Mirror of `availableHarnessesForKind`
 *  in `services/tauri/agentBackends.ts`. Used to validate the persisted
 *  override defensively — a stale override outside the allow-list falls
 *  back to the kind's default, same as the Rust resolver does. */
export const AVAILABLE_HARNESSES_BY_KIND: Readonly<Record<string, readonly string[]>> = {
  anthropic: ["claude_code"],
  custom_anthropic: ["claude_code"],
  codex_subscription: ["claude_code"],
  ollama: ["claude_code"],
  openai_api: ["claude_code"],
  custom_openai: ["claude_code"],
  codex_native: ["codex_app_server"],
  antigravity: ["antigravity_acp"],
  grok: ["acp"],
  custom_acp: ["acp"],
};

/**
 * Compute the harness a backend will *actually* resolve to at send
 * time. Mirrors `AgentBackendConfig::effective_harness` on the Rust
 * side: the persisted override when it's in the kind's allow-list,
 * otherwise the kind's default.
 */
function resolveEffectiveHarness(
  source: BackendRegistrySource,
): string | undefined {
  if (!source.kind) return undefined;
  const allowed = AVAILABLE_HARNESSES_BY_KIND[source.kind];
  const override = source.runtime_harness ?? undefined;
  return override && allowed?.includes(override)
    ? override
    : DEFAULT_HARNESS_BY_KIND[source.kind];
}

type ParsedModelVersion = {
  prefix: string;
  versionKey: string;
  versionParts: number[];
  suffix: string;
};

type RankedBackendModel = {
  model: BackendRegistryModel;
  index: number;
  parsed: ParsedModelVersion | undefined;
};

const PRIMARY_BACKEND_VERSION_BANDS = 2;

function parseModelVersion(model: BackendRegistryModel): ParsedModelVersion | undefined {
  const text = `${model.id} ${model.label}`.toLowerCase();
  // Heuristic for provider-supplied model ids, not a strict semantic-version
  // parser. We intentionally keep variant suffixes inside the same prefix band
  // so API-family lists (for example gpt-5.x plus codex/spark variants) do not
  // promote every cosmetic suffix into the primary group.
  const match = text.match(/\b([a-z][a-z0-9]*)(?:[-\s]?)(\d+(?:[.-]\d+)*)([a-z0-9-]*)\b/);
  if (!match) return undefined;
  const versionParts = match[2]
    .split(/[.-]/)
    .map((part) => Number.parseInt(part, 10));
  if (versionParts.some((part) => !Number.isFinite(part))) return undefined;
  return {
    prefix: match[1],
    versionKey: versionParts.join("."),
    versionParts,
    suffix: match[3] ?? "",
  };
}

function compareVersionPartsDesc(a: readonly number[], b: readonly number[]): number {
  const length = Math.max(a.length, b.length);
  for (let i = 0; i < length; i += 1) {
    const diff = (b[i] ?? 0) - (a[i] ?? 0);
    if (diff !== 0) return diff;
  }
  return 0;
}

function rankBackendModels(models: readonly BackendRegistryModel[]): RankedBackendModel[] {
  const prefixOrder = new Map<string, number>();
  const ranked = models.map((model, index) => {
    const parsed = parseModelVersion(model);
    if (parsed && !prefixOrder.has(parsed.prefix)) {
      prefixOrder.set(parsed.prefix, prefixOrder.size);
    }
    return { model, index, parsed };
  });

  return ranked.sort((a, b) => {
    if (!a.parsed && !b.parsed) return a.index - b.index;
    if (!a.parsed) return 1;
    if (!b.parsed) return -1;

    const prefixDiff =
      (prefixOrder.get(a.parsed.prefix) ?? a.index) -
      (prefixOrder.get(b.parsed.prefix) ?? b.index);
    if (prefixDiff !== 0) return prefixDiff;

    const versionDiff = compareVersionPartsDesc(
      a.parsed.versionParts,
      b.parsed.versionParts,
    );
    if (versionDiff !== 0) return versionDiff;

    const suffixDiff = a.parsed.suffix.localeCompare(b.parsed.suffix);
    if (suffixDiff !== 0) return suffixDiff;
    return a.index - b.index;
  });
}

function primaryVersionKeysByPrefix(
  ranked: readonly RankedBackendModel[],
): Map<string, Set<string>> {
  const keys = new Map<string, Set<string>>();
  for (const entry of ranked) {
    if (!entry.parsed) continue;
    const versions = keys.get(entry.parsed.prefix) ?? new Set<string>();
    if (versions.size < PRIMARY_BACKEND_VERSION_BANDS) {
      versions.add(entry.parsed.versionKey);
      keys.set(entry.parsed.prefix, versions);
    }
  }
  return keys;
}

export function shouldExposeBackendModels(
  backend: BackendRegistrySource,
  alternativeBackendsEnabled: boolean,
  codexEnabled = false,
  antigravityEnabled = false,
): boolean {
  if (!backend.enabled || backend.id === "anthropic") return false;
  if (backend.kind === "codex_subscription") return false;
  if (backend.kind === "codex_native") return codexEnabled;
  // Antigravity has its own switch, like Codex; Agent providers covers
  // Grok Build, Ollama, OpenAI API and custom providers.
  if (backend.kind === "antigravity") return antigravityEnabled;
  return alternativeBackendsEnabled;
}

export function buildModelRegistry(
  alternativeBackendsEnabled: boolean,
  backends: readonly BackendRegistrySource[],
  codexEnabled = false,
  antigravityEnabled = false,
): readonly Model[] {
  let models: Model[] | undefined;
  const groupLabels = distinctBackendLabels(backends);
  for (const backend of backends) {
    if (!shouldExposeBackendModels(
      backend,
      alternativeBackendsEnabled,
      codexEnabled,
      antigravityEnabled,
    )) continue;
    const target = models ??= [...MODELS];
    collectFlatBackendModels(
      backend,
      resolvePickerModels(backend),
      target,
      groupLabels.get(backend.id) ?? backendGroupLabel(backend),
    );
  }
  return models ?? MODELS;
}

function backendGroupLabel(backend: Pick<BackendRegistrySource, "label" | "kind">): string {
  return backend.kind === "codex_native" ? "Codex" : backend.label;
}

/**
 * Display names for `backends`, keyed by id, with repeats numbered: the
 * second "example.com" becomes "example.com (2)".
 *
 * The picker groups models under their provider's name, so two providers
 * with the same name would be merged into one list with no way to tell
 * their models apart, which happens as soon as two API endpoints on the
 * same host are added. Settings uses the same names for its endpoint tabs,
 * so a tab and its picker group always read alike. Numbering counts every
 * backend given, enabled or not, which keeps a name stable when another
 * endpoint is switched off.
 */
export function distinctBackendLabels(
  backends: readonly Pick<BackendRegistrySource, "id" | "label" | "kind">[],
): Map<string, string> {
  const seen = new Map<string, number>();
  const labels = new Map<string, string>();
  for (const backend of backends) {
    const label = backendGroupLabel(backend);
    // The legacy Codex gateway row is never listed anywhere, so it must not
    // take the plain "Codex" name from the native Codex backend.
    if (backend.kind === "codex_subscription") {
      labels.set(backend.id, label);
      continue;
    }
    const count = (seen.get(label) ?? 0) + 1;
    seen.set(label, count);
    labels.set(backend.id, count === 1 ? label : `${label} (${count})`);
  }
  return labels;
}

type PickerModels = {
  models: readonly BackendRegistryModel[];
  /** Ids the user chose by hand (left checked in a narrowed list, or typed
   *  as a custom id). These are never demoted behind the "More" disclosure. */
  chosenIds: ReadonlySet<string>;
};

const NO_CHOSEN_IDS: ReadonlySet<string> = new Set();

function resolvePickerModels(backend: BackendRegistrySource): PickerModels {
  const discovered = backend.discovered_models;
  const custom = backend.kind === "openai_api" ? backend.manual_models : [];
  if (discovered.length === 0 && custom.length === 0) {
    return { models: backend.manual_models, chosenIds: NO_CHOSEN_IDS };
  }
  const hidden = new Set(backend.hidden_models ?? []);
  const candidates = [...discovered, ...custom];
  const listed =
    hidden.size === 0
      ? candidates
      : candidates.filter(
          (model) => !hidden.has(model.id) || model.id === backend.default_model,
        );
  const narrowed = listed.length < candidates.length;
  if (!narrowed && custom.length === 0) {
    return { models: listed, chosenIds: NO_CHOSEN_IDS };
  }
  return {
    models: listed,
    chosenIds: new Set((narrowed ? listed : custom).map((model) => model.id)),
  };
}

/**
 * The models a backend contributes to the picker, before ranking.
 *
 * - **Discovery wins over seeds.** With nothing discovered, the manual
 *   entries stand in (seeded fallbacks, or a card that was never refreshed).
 * - **Unchecked models are left out.** An OpenAI-compatible endpoint can
 *   report hundreds of models; the ones the user unchecked in Settings
 *   (`hidden_models`) are dropped. A model the backend starts reporting
 *   later is listed until it is unchecked too.
 * - **The default model always shows**, so the id a new session resolves to
 *   is never missing from the picker.
 * - **Custom ids list alongside discovered ones.** On `openai_api` the
 *   manual entries are ids the user typed because the endpoint doesn't
 *   report them, so they are added to the discovered models instead of
 *   being replaced by them.
 *
 * This only decides what is *listed*. The Rust resolver still accepts any id
 * the backend reports, checked or not.
 */
export function pickerBackendModels(
  backend: BackendRegistrySource,
): readonly BackendRegistryModel[] {
  return resolvePickerModels(backend).models;
}

function collectFlatBackendModels(
  backend: BackendRegistrySource,
  { models: backendModels, chosenIds }: PickerModels,
  target: Model[],
  providerDisplayLabel: string,
): void {
  const rankedModels = rankBackendModels(backendModels);
  const primaryVersions = primaryVersionKeysByPrefix(rankedModels);
  const seen = new Set<string>();
  // Compute the effective harness once per backend.
  const runtimeHarness = resolveEffectiveHarness(backend);
  for (const entry of rankedModels) {
    const { model } = entry;
    if (!model.id || seen.has(model.id)) continue;
    seen.add(model.id);
    const isNativeCodex = backend.kind === "codex_native";
    // A model the user picked by hand stays in the primary list however
    // old its version band looks: hiding it behind "More" would undo the
    // choice.
    const isOlderBackendVersion = entry.parsed && !chosenIds.has(model.id)
      ? !primaryVersions.get(entry.parsed.prefix)?.has(entry.parsed.versionKey)
      : false;
    target.push({
      id: model.id,
      label: model.label || model.id,
      group: providerDisplayLabel,
      extraUsage: false,
      legacy: isOlderBackendVersion,
      providerId: backend.id,
      providerLabel: providerDisplayLabel,
      providerKind: backend.kind,
      providerQualifiedId: `${backend.id}/${model.id}`,
      runtimeHarness,
      supportsThinking: isNativeCodex || backend.capabilities.thinking,
      supportsEffort: isNativeCodex || backend.capabilities.effort,
      supportsFastMode: isNativeCodex || backend.capabilities.fast_mode,
      contextWindowTokens: model.context_window_tokens,
      cyberAccess: model.cyber_access,
    });
  }
}

export function resolveModelSelection(
  registry: readonly Model[],
  input: string,
): Model | undefined {
  const normalized = input.trim().toLowerCase();
  return registry.find(
    (model) =>
      model.id.toLowerCase() === normalized ||
      model.providerQualifiedId?.toLowerCase() === normalized,
  );
}

export function findModelInRegistry(
  registry: readonly Model[],
  modelId: string | undefined,
  providerId = "anthropic",
): Model | undefined {
  if (!modelId) return undefined;
  const normalizedProvider = providerId || "anthropic";
  return (
    registry.find(
      (model) =>
        model.id === modelId &&
        (model.providerId ?? "anthropic") === normalizedProvider,
    ) ??
    registry.find(
      (model) => model.providerQualifiedId === `${normalizedProvider}/${modelId}`,
    ) ??
    registry.find((model) => model.id === modelId && !model.providerId) ??
    registry.find((model) => model.id === modelId)
  );
}

/**
 * Strict variant of {@link findModelInRegistry}: resolves only when the
 * entry's own backend matches `providerId`.
 *
 * `findModelInRegistry` deliberately ends with two cross-provider bare-id
 * fallbacks so a loosely-specified selection (a user typing
 * `/model gpt-5.5` without naming a backend) still lands somewhere. That is
 * wrong for anything holding a *persisted* `(model, provider)` pair, where
 * the provider is part of the stored identity: if the named backend is
 * disabled and some other one happens to expose the same model id, the
 * lenient lookup silently substitutes that other backend — which can also
 * mean a different runtime harness (`codex_app_server` vs `claude_code`).
 *
 * Callers holding a persisted pair want "resolve exactly, or tell me it's
 * unavailable" instead, so they can fall back deliberately rather than
 * silently running somewhere the user never chose.
 *
 * Curated Claude Code entries carry no `providerId` and normalize to
 * `"anthropic"`, matching how the pair is persisted.
 */
export function findProviderQualifiedModel(
  registry: readonly Model[],
  modelId: string | null | undefined,
  providerId: string | null | undefined,
): Model | undefined {
  if (!modelId) return undefined;
  const normalizedProvider = providerId || "anthropic";
  const entry = findModelInRegistry(registry, modelId, normalizedProvider);
  if (!entry) return undefined;
  return (entry.providerId ?? "anthropic") === normalizedProvider
    ? entry
    : undefined;
}

/**
 * Resolve the runtime harness a given model resolves to at send time.
 *
 * Used by the chat-toolbar model picker to decide whether a model swap
 * is a warm in-place change (same harness — the persistent subprocess
 * gets respawned with `--model <new>` and `--resume <prior-sid>`, full
 * conversation preserved) or a cross-harness migration (different
 * transcript format — the prior transcript can't be replayed wire-for-wire,
 * so the backend mints a fresh session id and seeds a synthetic
 * `<conversation-history>` prelude into the next user turn via
 * `prepare_cross_harness_migration` so the new harness still sees the
 * preceding turns).
 *
 * Returns `undefined` only when the model isn't in the registry at all.
 * Curated Claude Code entries in `MODELS` don't carry a `runtimeHarness`
 * field — they're always `claude_code`, which we substitute here so
 * callers don't need to special-case the curated list.
 */
export function getHarnessForModel(
  registry: readonly Model[],
  modelId: string | undefined,
  providerId = "anthropic",
): string | undefined {
  const entry = findModelInRegistry(registry, modelId, providerId);
  if (!entry) return undefined;
  return entry.runtimeHarness ?? "claude_code";
}
