import type { AgentBackendConfig, AgentBackendModel } from "../../services/tauri";
import { MODELS } from "../chat/modelRegistry";
import { backendModelRows, supportsModelCuration } from "./backendModelSelection";

export const WORKSPACE_NAMING_MODEL_PREFIX = "workspace_naming_model:";

export function workspaceNamingModelKey(backendId: string): string {
  return `${WORKSPACE_NAMING_MODEL_PREFIX}${backendId}`;
}

export function parseWorkspaceNamingModels(
  entries: readonly [string, string][],
): Record<string, string> {
  const result: Record<string, string> = {};
  for (const [key, value] of entries) {
    if (!key.startsWith(WORKSPACE_NAMING_MODEL_PREFIX)) continue;
    const backendId = key.slice(WORKSPACE_NAMING_MODEL_PREFIX.length).trim();
    const model = value.trim();
    if (backendId && model) {
      result[backendId] = model;
    }
  }
  return result;
}

export interface NamingModelChoice {
  id: string;
  label: string;
}

const EXCLUDED_NON_CHAT_TOKENS = [
  "audio",
  "tts",
  "realtime",
  "transcribe",
  "embed",
  "whisper",
  "dall-e",
  "image",
  "moderation",
  "orchestrator",
  "vision-preview",
] as const;

function isNonChatOrSpecialized(lowerId: string): boolean {
  return EXCLUDED_NON_CHAT_TOKENS.some((token) => lowerId.includes(token));
}

function modelHasToken(lowerId: string, token: string): boolean {
  if (token.includes("-")) {
    return lowerId.includes(token);
  }
  return lowerId.split(/[^a-z0-9]+/).includes(token);
}

function extractVersionNumbers(id: string): number[] {
  const nums: number[] = [];
  let current: number | null = null;
  for (let i = 0; i < id.length; i += 1) {
    const code = id.charCodeAt(i);
    if (code >= 48 && code <= 57) {
      current = (current ?? 0) * 10 + (code - 48);
    } else if (current !== null) {
      nums.push(current);
      current = null;
      if (nums.length >= 3) break;
    }
  }
  if (current !== null && nums.length < 3) {
    nums.push(current);
  }
  return nums;
}

function compareVersions(a: readonly number[], b: readonly number[]): number {
  const len = Math.max(a.length, b.length);
  for (let i = 0; i < len; i += 1) {
    const av = a[i] ?? 0;
    const bv = b[i] ?? 0;
    if (av !== bv) return av - bv;
  }
  return 0;
}

function availableNamingCandidates(backend: AgentBackendConfig): AgentBackendModel[] {
  let source: AgentBackendModel[];
  if (backend.discovered_models.length > 0) {
    source = [...backend.discovered_models];
    if (backend.kind === "openai_api") {
      for (const manual of backend.manual_models) {
        if (!source.some((m) => m.id === manual.id)) {
          source.push(manual);
        }
      }
    }
  } else {
    source = [...backend.manual_models];
  }
  const hidden = backend.hidden_models ?? [];
  if (hidden.length === 0) return source;
  const hiddenSet = new Set(hidden);
  const visible = source.filter((m) => !hiddenSet.has(m.id));
  return visible.length > 0 ? visible : source;
}

function pickSmallModel(
  candidates: readonly AgentBackendModel[],
  tiers: readonly (readonly string[])[],
  excludeCloud: boolean,
): NamingModelChoice | null {
  for (const tier of tiers) {
    let best: { model: AgentBackendModel; version: number[] } | null = null;
    for (const model of candidates) {
      const lower = model.id.toLowerCase();
      if (excludeCloud && lower.includes(":cloud")) continue;
      if (isNonChatOrSpecialized(lower)) continue;
      if (!tier.some((token) => modelHasToken(lower, token))) continue;
      const version = extractVersionNumbers(lower);
      if (!best || compareVersions(version, best.version) > 0) {
        best = { model, version };
      }
    }
    if (best) {
      return { id: best.model.id, label: best.model.label || best.model.id };
    }
  }
  return null;
}

function findChoiceById(
  candidates: readonly AgentBackendModel[],
  id: string | null | undefined,
): NamingModelChoice | null {
  const trimmed = id?.trim();
  if (!trimmed) return null;
  const found = candidates.find((m) => m.id === trimmed);
  return { id: trimmed, label: found?.label || trimmed };
}

/**
 * Mirrors `claudette::agent::default_auto_naming_model` so the Settings UI's
 * `Auto (<Model>)` label matches what the Rust backend will pick at runtime.
 */
export function defaultAutoNamingModel(
  backend: AgentBackendConfig,
): NamingModelChoice | null {
  if (backend.kind === "anthropic") {
    const haiku = MODELS.find((m) => m.id === "haiku");
    return { id: "haiku", label: haiku?.label ?? "Haiku 4.5" };
  }
  if (backend.kind === "ollama") {
    // Ollama keeps the active chat model hot in VRAM when Auto is selected.
    return null;
  }

  const candidates = availableNamingCandidates(backend);
  if (backend.kind === "codex_native" || backend.kind === "codex_subscription") {
    const tiers = [["luna"], ["nano"], ["mini"], ["spark"], ["flash", "lite", "small"]];
    return (
      pickSmallModel(candidates, tiers, true) ??
      pickSmallModel(candidates, tiers, false) ??
      findChoiceById(candidates, backend.default_model) ??
      (candidates[0] ? { id: candidates[0].id, label: candidates[0].label || candidates[0].id } : null)
    );
  }

  if (backend.kind === "antigravity") {
    const tiers = [
      ["flash-lite", "flash"],
      ["carbon", "argon"],
      ["haiku", "nano", "mini", "lite", "small"],
    ];
    return (
      pickSmallModel(candidates, tiers, true) ??
      findChoiceById(candidates, backend.default_model) ??
      (candidates[0] ? { id: candidates[0].id, label: candidates[0].label || candidates[0].id } : null)
    );
  }

  const tiers = [
    ["haiku"],
    ["flash-lite", "flash"],
    ["luna", "nano", "mini", "spark"],
    ["lite", "small"],
  ];
  return (
    pickSmallModel(candidates, tiers, true) ??
    findChoiceById(candidates, backend.default_model) ??
    (candidates[0] ? { id: candidates[0].id, label: candidates[0].label || candidates[0].id } : null)
  );
}

/**
 * Options shown in a backend card's "Workspace naming model" picker.
 * Always preserves an already-saved value even if the model isn't currently
 * in the discovered/checked list.
 */
export function namingModelOptionsForBackend(
  backend: AgentBackendConfig,
  selectedValue: string,
): NamingModelChoice[] {
  const seen = new Set<string>();
  const choices: NamingModelChoice[] = [];
  const push = (id: string, label: string) => {
    if (!id || seen.has(id)) return;
    seen.add(id);
    choices.push({ id, label: label || id });
  };

  if (backend.kind === "anthropic") {
    for (const model of MODELS) {
      push(model.id, model.label);
    }
  } else if (supportsModelCuration(backend)) {
    for (const row of backendModelRows(backend)) {
      if (row.selected) {
        push(row.id, row.label);
      }
    }
  } else {
    for (const model of [...backend.discovered_models, ...backend.manual_models]) {
      push(model.id, model.label);
    }
  }

  const trimmedSelected = selectedValue.trim();
  if (trimmedSelected && !seen.has(trimmedSelected)) {
    // Try to recover a friendly label from any undiscovered/unchecked entry.
    const known = [...backend.discovered_models, ...backend.manual_models].find(
      (m) => m.id === trimmedSelected,
    );
    push(trimmedSelected, known?.label || trimmedSelected);
  }

  return choices;
}
