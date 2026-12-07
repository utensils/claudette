/**
 * Pure derivation for the tab strip's "+" (new chat) menu: which agent
 * backends a chat can start with, which quick openers exist, which pinned
 * prompts open their own chat, and the filter over all of them.
 *
 * Kept free of React and the store so the rules are unit-testable.
 */

import type { AgentBackendConfig } from "../../services/tauri/agentBackends";
import type { PinnedPrompt } from "../../services/tauri/pinnedPrompts";
import type { AppCategory } from "../../types/apps";
import type { IconName } from "../ui";
import { appCategoryIconName } from "./appCategoryIcon";
import {
  findModelInRegistry,
  findProviderQualifiedModel,
  shouldExposeBackendModels,
  type Model,
} from "./modelRegistry";

/** A model to apply to the new chat, in the ids `applySelectedModel` takes. */
export interface NewChatModelChoice {
  model: string;
  provider: string;
}

export interface NewChatAgentItem {
  /** Stable React key. */
  key: string;
  /** Backend id, or null for the synthetic "default agent" row used when
   *  the default backend is not (yet) in the loaded list. */
  backendId: string | null;
  /** Backend label ("Claude Code", "Codex"). Null on the synthetic row,
   *  which the menu labels itself. */
  label: string | null;
  /** Model label shown under the name ("Opus 5.5"). */
  modelLabel: string | null;
  /** True for the first row: it starts a chat exactly like the plain "+"
   *  did before the menu existed (the configured default agent and model). */
  isDefault: boolean;
  /** Model applied to a non-default chat right after it is created. Null
   *  on the default row, which keeps the new session's own defaults. */
  model: NewChatModelChoice | null;
}

/**
 * The model a new chat opens on when nothing was chosen for it: the
 * `default_model` / `default_agent_backend` app settings, falling back to
 * Opus on Claude Code. ComposerToolbar uses this for a session with no
 * stored model, so the "+" menu's default row labels the same model.
 */
export function resolveNewChatDefaultModel(
  defaultModelSetting: string | null | undefined,
  defaultBackendSetting: string | null | undefined,
): NewChatModelChoice {
  return {
    model: defaultModelSetting ?? "opus",
    provider: defaultBackendSetting ?? ANTHROPIC_ID,
  };
}

export interface DeriveNewChatAgentsArgs {
  agentBackends: readonly AgentBackendConfig[];
  defaultAgentBackendId: string;
  /** What a new chat opens on (`resolveNewChatDefaultModel`); labels the
   *  default row. Null while the settings are loading: no label. */
  newChatDefault: NewChatModelChoice | null;
  alternativeBackendsEnabled: boolean;
  codexEnabled: boolean;
  antigravityEnabled: boolean;
  /** `buildModelRegistry` output for the same gate inputs. */
  registry: readonly Model[];
}

const ANTHROPIC_ID = "anthropic";

function backendLabel(backend: AgentBackendConfig): string {
  // Matches the registry's provider label for native Codex.
  return backend.kind === "codex_native" ? "Codex" : backend.label;
}

/**
 * Whether a backend may start a chat. Claude Code (`anthropic`) is always
 * available while enabled; every other backend goes through the same gate
 * the model picker uses (`shouldExposeBackendModels`), so the menu never
 * offers a backend whose models the picker would hide.
 */
function isStartableBackend(
  backend: AgentBackendConfig,
  alternativeBackendsEnabled: boolean,
  codexEnabled: boolean,
  antigravityEnabled: boolean,
): boolean {
  if (backend.id === ANTHROPIC_ID) return backend.enabled;
  return shouldExposeBackendModels(
    backend,
    alternativeBackendsEnabled,
    codexEnabled,
    antigravityEnabled,
  );
}

/** The model a new chat on `backend` should use, resolved in the registry. */
export function resolveBackendStartModel(
  backend: AgentBackendConfig,
  registry: readonly Model[],
): Model | null {
  const provider = backend.id;
  if (backend.default_model) {
    const entry = findProviderQualifiedModel(registry, backend.default_model, provider);
    if (entry) return entry;
  }
  const own = registry.filter((m) => (m.providerId ?? ANTHROPIC_ID) === provider);
  return own.find((m) => !m.legacy) ?? own[0] ?? null;
}

/**
 * The "New chat with" rows, default first.
 *
 * The first row is always the default agent and starts a chat the same way
 * the plain "+" button did (no model override), so muscle memory and the
 * `global.new-tab` shortcut keep their meaning. When the default backend
 * isn't in the loaded list the first row is a synthetic one with
 * `backendId: null`.
 */
export function deriveNewChatAgents({
  agentBackends,
  defaultAgentBackendId,
  alternativeBackendsEnabled,
  codexEnabled,
  antigravityEnabled,
  registry,
  newChatDefault,
}: DeriveNewChatAgentsArgs): NewChatAgentItem[] {
  const rows: NewChatAgentItem[] = [];
  // The default row starts a chat with no override, so it opens on the
  // app's default model, not the backend's own default_model.
  const defaultModelLabel = newChatDefault
    ? (findModelInRegistry(registry, newChatDefault.model, newChatDefault.provider)?.label ??
      null)
    : null;
  let defaultRow: NewChatAgentItem | null = null;
  for (const backend of agentBackends) {
    if (
      !isStartableBackend(backend, alternativeBackendsEnabled, codexEnabled, antigravityEnabled)
    ) continue;
    const model = resolveBackendStartModel(backend, registry);
    const isDefault = backend.id === defaultAgentBackendId;
    // A non-default backend without any resolvable model can't be started
    // with a specific model, so it isn't offered.
    if (!model && !isDefault) continue;
    const row: NewChatAgentItem = {
      key: `backend:${backend.id}`,
      backendId: backend.id,
      label: backendLabel(backend),
      modelLabel: isDefault ? defaultModelLabel : (model?.label ?? null),
      isDefault,
      model: isDefault || !model
        ? null
        : { model: model.id, provider: model.providerId ?? ANTHROPIC_ID },
    };
    if (isDefault) defaultRow = row;
    else rows.push(row);
  }
  return [
    defaultRow ?? {
      key: "backend:default",
      backendId: null,
      label: null,
      modelLabel: defaultModelLabel,
      isDefault: true,
      model: null,
    },
    ...rows,
  ];
}

export type NewChatOpenerId = "terminal" | "file" | "editor";

/**
 * Quick openers shown above the agent list. Only openers the app already
 * has: the terminal panel, the file finder, and the workspace's preferred
 * external editor when one was detected and there is a worktree to open.
 */
export function deriveNewChatOpeners({
  hasWorktree,
  hasEditorApp,
}: {
  hasWorktree: boolean;
  hasEditorApp: boolean;
}): NewChatOpenerId[] {
  const openers: NewChatOpenerId[] = ["terminal", "file"];
  if (hasWorktree && hasEditorApp) openers.push("editor");
  return openers;
}

/** Glyph for a quick opener. The external-app opener is whatever app the
 *  workspace prefers (an editor, Finder, a terminal, an IDE), so its glyph
 *  follows that app's category: Finder gets `folder-open`, not `code`. */
export function newChatOpenerIconName(
  id: NewChatOpenerId,
  editorCategory: AppCategory | null,
): IconName {
  switch (id) {
    case "terminal":
      return "terminal";
    case "file":
      return "search";
    case "editor":
      return editorCategory ? appCategoryIconName(editorCategory) : "code";
  }
}

/** Pinned prompts that open their own chat, in the composer's merge order
 *  (repo prompts first, then globals). */
export function newChatPinnedPrompts(prompts: readonly PinnedPrompt[]): PinnedPrompt[] {
  return prompts.filter((p) => p.new_session);
}

/** Case-insensitive substring match over any of the given texts. An empty
 *  query matches everything. */
export function matchesNewChatFilter(
  query: string,
  ...texts: (string | null | undefined)[]
): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  return texts.some((text) => !!text && text.toLowerCase().includes(q));
}
