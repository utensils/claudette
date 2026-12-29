import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { SafeTrans } from "../../shared/SafeTrans";
import type { TFunction } from "i18next";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useAppStore } from "../../../stores/useAppStore";
import { useCopyToClipboard } from "../../../hooks/useCopyToClipboard";
import {
  getEnvSources,
  getEnvTargetWorktree,
  listEnvProviderDisabled,
  reloadEnv,
  setEnvProviderEnabled,
} from "../../../services/env";
import {
  getClaudettePluginRepoSettings,
  listClaudettePlugins,
  setClaudettePluginRepoSetting,
} from "../../../services/claudettePlugins";
import type {
  ClaudettePluginInfo,
  PluginSettingField,
} from "../../../types/claudettePlugins";
import type { EnvSourceInfo, EnvTarget } from "../../../types/env";
import { PluginSettingInput } from "../PluginSettingInput";
import { classifyPostActionError } from "../../modals/EnvTrustModal";
import { summarizeError } from "../../modals/envTrustFormat";
import { CODE_BLOCKED } from "../../../utils/codeTrust";
import { envProviderCategoryColor } from "./envProviderCategory";
import styles from "../Settings.module.css";

type TFn = TFunction<"settings">;

interface EnvPanelProps {
  target: EnvTarget;
}

/**
 * Per-provider status color. Matches the MCP server row palette so the
 * Environment section reads with the same visual grammar:
 *
 *   green  — active + fresh eval
 *   blue   — active + cache hit (same semantic as MCP "connected")
 *   red    — error (direnv blocked, mise untrusted, flake eval failed)
 *   dim    — not detected, disabled, OR required CLI not installed
 */
function stateColor(source: EnvSourceInfo): string {
  if (source.unavailable) return "var(--text-faint)";
  if (!source.enabled) return "var(--text-faint)";
  if (source.error === CODE_BLOCKED) return "var(--text-faint)";
  if (source.error) return "var(--status-stopped)";
  if (!source.detected) return "var(--text-faint)";
  return source.cached ? "var(--status-idle)" : "var(--status-running)";
}

function stateBadge(t: TFn, source: EnvSourceInfo): string {
  // "not installed" is a system-capability state — distinct from
  // "disabled" (user toggled off) so users know whether the fix is
  // toggling Claudette or installing the underlying tool.
  if (source.unavailable) return t("env_panel_state_not_installed");
  if (!source.enabled) return t("env_panel_state_disabled");
  if (source.error === CODE_BLOCKED) return t("env_panel_state_code_blocked");
  if (source.error) return t("env_panel_state_error");
  if (!source.detected) return t("env_panel_state_not_detected");
  return source.cached ? t("env_panel_state_cached") : t("env_panel_state_fresh");
}

/**
 * Required-CLI hint per bundled provider — names the tool the user
 * needs to install for the plugin to apply. Returned as the toggle's
 * tooltip when the plugin is in the `unavailable` state. Generic
 * fallback for third-party providers names "the required CLI" so we
 * never claim it's a specific tool we don't know about.
 */
function unavailableTooltip(t: TFn, pluginName: string): string {
  // CLI availability is probed once at PluginRegistry discovery; the
  // user has to restart Claudette to pick up a newly-installed tool.
  // Be explicit so the toggle's tooltip doesn't promise live recovery.
  const restartHint = t("env_panel_restart_hint");
  switch (pluginName) {
    case "env-nix-devshell":
      return t("env_panel_install_tool_tooltip", { tool: "nix" });
    case "env-mise":
      return t("env_panel_install_tool_tooltip", { tool: "mise" });
    case "env-direnv":
      return t("env_panel_install_tool_tooltip", { tool: "direnv" });
    default:
      return t("env_panel_cli_missing_tooltip", { hint: restartHint });
  }
}

function formatRelativeTime(t: TFn, ms: number): string {
  if (!ms) return "";
  const now = Date.now();
  const diff = Math.max(0, now - ms);
  if (diff < 5_000) return t("env_panel_time_just_now");
  if (diff < 60_000) return t("env_panel_time_seconds_ago", { count: Math.floor(diff / 1000) });
  if (diff < 3_600_000) return t("env_panel_time_minutes_ago", { count: Math.floor(diff / 60_000) });
  if (diff < 86_400_000) return t("env_panel_time_hours_ago", { count: Math.floor(diff / 3_600_000) });
  return new Date(ms).toLocaleDateString();
}

/** Detect whether a row's error string is a trust-class failure (one
 *  the EnvTrustModal can actually resolve via mise trust / direnv allow).
 *  Wraps `classifyPostActionError` so EnvPanel reuses the same matcher
 *  the modal uses for post-action verification — keeps both surfaces
 *  agreeing on what counts as "trust class". */
function isTrustClassError(error: string | null | undefined): boolean {
  if (!error) return false;
  return (
    classifyPostActionError({ error }).kind === "still-blocked"
  );
}

// summarizeError lives in ../../modals/envTrustFormat so both this
// proactive entry point and the event-driven modal share the same
// cleaner. See its module doc for the strip-order contract.

/**
 * Environment providers panel for a workspace.
 *
 * Mirrors the MCP servers list pattern (mcpRow/mcpInfo/mcpActions + toggle
 * switch) so the Settings page reads consistently. Each row represents one
 * env-provider plugin; users can toggle individual providers off (e.g. a
 * repo has both mise.toml and flake.nix but the user only wants the Nix
 * devshell active) without touching the others.
 *
 * Trust-class failures (mise untrusted, direnv blocked) route through
 * the shared EnvTrustModal — same flow whether the failure was caught
 * proactively by `prepare_workspace_environment` or surfaced by the
 * user toggling a provider back on from this panel. Keeping the trust
 * UI in one component (instead of inline-in-row buttons) avoids the
 * "two paths that drift" problem we hit before this refactor.
 *
 * Non-trust errors (broken TOML, flake eval failure) still surface
 * inline through a small "Details" disclosure — the modal isn't the
 * right surface for those, and re-running the trust command wouldn't
 * help anyway.
 *
 * The "Reload" footer button evicts the backend cache for every provider
 * in this workspace — useful after running `direnv allow` / `mise trust`
 * outside Claudette and wanting the new state reflected immediately.
 */
export function EnvPanel({ target }: EnvPanelProps) {
  const { t } = useTranslation("settings");
  const [sources, setSources] = useState<EnvSourceInfo[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [fetchError, setFetchError] = useState<string | null>(null);
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  // Per-plugin manifest info (settings_schema, globally-enabled flag,
  // current effective values). We keep this map alongside the
  // resolved-sources rows so each row can render its per-repo
  // settings form inline — keeping all per-provider concerns
  // (status, enable toggle, settings overrides) in one card instead
  // of as a separate "Env provider overrides" section beneath.
  const [pluginInfo, setPluginInfo] = useState<
    Record<string, ClaudettePluginInfo>
  >({});
  // Per-repo override values for each plugin's settings, lazily loaded
  // on first expansion of the row's settings drawer. Shape: `{ plugin
  // -> { key -> value } }`.
  const [repoOverrides, setRepoOverrides] = useState<
    Record<string, Record<string, unknown>>
  >({});
  const [overridesLoaded, setOverridesLoaded] = useState<Set<string>>(
    new Set(),
  );
  const repoIdForOverrides =
    target.kind === "repo" ? target.repo_id : null;

  // Key the env-progress store lookup the same way the dispatcher
  // emits events: workspace targets use the workspace_id; repo
  // targets use a synthetic `repo:{id}` key. This matches what
  // `prepare_workspace_environment` / `get_env_sources` send through
  // `TauriEnvProgressSink` so the panel can render the same
  // "Loading env-direnv (Ns)…" hint the sidebar shows.
  const envProgressKey =
    target.kind === "workspace"
      ? target.workspace_id
      : `repo:${target.repo_id}`;
  const envProgress = useAppStore(
    (s) => s.workspaceEnvironment?.[envProgressKey],
  );
  // Resolve the repo this panel is acting on so trust-modal callers
  // always have a repo_id, even in workspace-target mode. The trust
  // decision applies to the repository; the workspace is just the
  // probe point. Falls back to null if we can't find the workspace
  // (rare — would mean a stale settings panel referencing a deleted
  // workspace), in which case the inline trust button is suppressed.
  const repoIdForModal = useAppStore((s) => {
    if (target.kind === "repo") return target.repo_id;
    return (
      s.workspaces.find((w) => w.id === target.workspace_id)?.repository_id ??
      null
    );
  });
  const openModal = useAppStore((s) => s.openModal);
  // We watch this transition to know when EnvTrustModal closes (auto-
  // close on resolve, Cancel, or user-driven Disable) so the panel can
  // re-fetch sources — otherwise a successfully-trusted row keeps
  // showing ERROR because runEnvTrust / setEnvProviderEnabled don't
  // fire `env-cache-invalidated` themselves. Caught in UAT after the
  // initial refactor: click Resolve → Trust → modal closes → click
  // Resolve again on the same row → modal pops back up off stale
  // data. Codex P2 flagged the same regression independently.
  const activeModal = useAppStore((s) => s.activeModal);

  // Tick once a second while a resolve is in flight so the elapsed
  // counter updates without each render computing it on its own.
  const [elapsedSec, setElapsedSec] = useState(0);
  useEffect(() => {
    if (envProgress?.status !== "preparing" || !envProgress.started_at) {
      setElapsedSec(0);
      return;
    }
    const startedAt = envProgress.started_at;
    setElapsedSec(Math.floor((Date.now() - startedAt) / 1000));
    const id = setInterval(() => {
      setElapsedSec(Math.floor((Date.now() - startedAt) / 1000));
    }, 1000);
    return () => clearInterval(id);
  }, [envProgress?.status, envProgress?.started_at]);

  const refresh = useCallback(async () => {
    setLoading(true);
    setFetchError(null);
    try {
      const result = await getEnvSources(target);
      setSources(result);
      return result;
    } catch (e) {
      setFetchError(String(e));
      return null;
    } finally {
      setLoading(false);
    }
  }, [target]);

  // Kick off a cheap registry-only fetch in parallel with the resolve
  // pass so the toggle rows appear instantly, even on a fresh mount
  // where the full resolve (direnv/nix/mise) can take seconds. The
  // resolve result replaces the placeholder rows once it completes.
  // Reset panel state whenever the target changes. Without this, rows
  // from the previous repo/workspace linger until refresh() resolves,
  // and the placeholder fetch won't replace them because it only fills
  // when sources===null. Clearing expanded too avoids surfacing error
  // details from a different target.
  useEffect(() => {
    setSources(null);
    setExpanded(new Set());
    setRepoOverrides({});
    setOverridesLoaded(new Set());
  }, [target]);

  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        // Two cheap parallel reads — the plugin registry's
        // manifests AND the per-repo persisted disable set. Hydrating
        // the placeholder rows with the disabled set is what keeps the
        // toggle honest for repos where a provider is already disabled
        // while the much slower `getEnvSources` resolve is still in
        // flight. Without it the placeholder shows `enabled: true` for
        // every provider, and the user toggling a "disable" row would
        // be a no-op write that surfaces as a flicker rather than the
        // intent-preserving disable they wanted. Both calls are
        // best-effort: a failure on either degrades to "show the
        // placeholder with the field absent / default" rather than
        // failing the whole panel.
        const [plugins, disabledNames] = await Promise.all([
          listClaudettePlugins().catch(() => []),
          // listEnvProviderDisabled returns []  on any error path so
          // the catch is just here to harden against an unexpected
          // throw shape from the IPC layer.
          listEnvProviderDisabled(target).catch(() => [] as string[]),
        ]);
        if (cancelled) return;
        const disabledSet = new Set(disabledNames);
        // Snapshot the env-provider manifests so the per-row settings
        // drawer can render its form without an extra fetch. We index
        // by name so the row JSX can do an O(1) lookup; we keep ALL
        // env-providers (even disabled) so the form's `enabled` filter
        // is the single source of truth, not an upstream slice.
        const byName: Record<string, ClaudettePluginInfo> = {};
        for (const p of plugins) {
          if (p.kind === "env-provider") {
            byName[p.name] = p;
          }
        }
        setPluginInfo(byName);
        setSources((prev) => {
          // If the resolve pass already populated us (fast repo), keep it.
          if (prev !== null) return prev;
          return plugins
            .filter((p) => p.kind === "env-provider" && p.enabled)
            .map<EnvSourceInfo>((p) => ({
              plugin_name: p.name,
              display_name: p.display_name,
              detected: false,
              // Hydrate from the persisted per-repo disabled set so
              // already-disabled providers don't render as enabled
              // during the pre-resolve window.
              enabled: !disabledSet.has(p.name),
              // Placeholder rows pre-resolve. The real resolve fills in
              // the actual unavailable state from the registry's CLI
              // probe; until then assume installed so we don't flicker
              // a "not installed" badge for a tool the user does have.
              unavailable: false,
              vars_contributed: 0,
              cached: false,
              evaluated_at_ms: 0,
              error: null,
            }));
        });
      } catch {
        // Listing is best-effort scaffolding; the real resolve path
        // below will surface any fetch error.
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [target]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  // Refresh whenever EnvTrustModal closes. The effect's setup arm fires
  // when activeModal becomes "envTrust"; the cleanup arm fires when it
  // changes away from that — closing, switching to another modal, or
  // unmounting EnvPanel. We refresh on cleanup so the user sees the
  // updated row state (TRUSTED ⇒ "fresh"/"cached" pill, DISABLED ⇒
  // "disabled" pill) the moment the modal disappears. Cheap — the
  // dispatcher serves from cache when trust state didn't actually
  // change (e.g. Cancel).
  useEffect(() => {
    if (activeModal !== "envTrust") return;
    return () => {
      void refresh();
    };
  }, [activeModal, refresh]);

  // Reactive invalidation: when the Rust-side fs watcher detects that
  // a plugin's watched file changed (user edited `.envrc`, ran
  // `direnv allow`, modified `flake.lock`, etc.), the backend emits
  // `env-cache-invalidated` with the worktree path that changed. We
  // filter against our own target's worktree so an edit in repo B
  // doesn't make the panel viewing repo A rerun direnv/nix/mise.
  //
  // Debounced because editors often save + swap + touch, firing the
  // event 2-3 times in rapid succession. 300ms coalesces the bursts
  // into a single re-resolve.
  useEffect(() => {
    let unlisten: UnlistenFn | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let cancelled = false;
    (async () => {
      let targetWorktree: string | null = null;
      try {
        targetWorktree = await getEnvTargetWorktree(target);
      } catch {
        // If we can't resolve the target's worktree we can't filter
        // — leave reactive invalidation off for this target rather
        // than triggering refreshes for every unrelated edit.
        return;
      }
      if (cancelled) return;
      try {
        unlisten = await listen<{
          worktree_path: string;
          plugin_name: string;
        }>("env-cache-invalidated", (event) => {
          if (cancelled) return;
          if (event.payload.worktree_path !== targetWorktree) return;
          if (timer) clearTimeout(timer);
          timer = setTimeout(() => {
            void refresh();
          }, 300);
        });
      } catch {
        // Listen failure means the event bridge isn't wired up — fall
        // back to the existing manual Reload button. Silent is fine.
      }
    })();
    return () => {
      cancelled = true;
      if (timer) clearTimeout(timer);
      unlisten?.();
    };
  }, [target, refresh]);

  const handleReloadAll = useCallback(async () => {
    try {
      await reloadEnv(target);
      await refresh();
    } catch (e) {
      setFetchError(String(e));
    }
  }, [target, refresh]);

  /**
   * Open the EnvTrustModal for one specific provider. Builds the same
   * payload shape the `workspace_env_trust_needed` event would send,
   * but with `workspace_id: null` so the modal verifies against the
   * repo target instead of a (possibly missing) workspace. Caller is
   * responsible for confirming `repoIdForModal` is non-null and that
   * the source actually has a trust-class error.
   */
  const openTrustModalForPlugin = useCallback(
    (source: EnvSourceInfo) => {
      if (!repoIdForModal) return;
      const errorText = source.error ?? "";
      openModal("envTrust", {
        // When the panel is viewing a workspace target we DO have a
        // workspace_id, so wire it through — the modal can then
        // re-resolve + re-prepare the failing workspace so the user
        // gets immediate feedback in the chat composer. In repo mode
        // we pass null and the modal degrades to repo-scope verify.
        workspace_id:
          target.kind === "workspace" ? target.workspace_id : null,
        repo_id: repoIdForModal,
        plugins: [
          {
            plugin_name: source.plugin_name,
            message: summarizeError(errorText),
            config_path: null,
            error_excerpt: errorText,
          },
        ],
      });
    },
    [openModal, repoIdForModal, target],
  );

  const handleToggle = useCallback(
    async (pluginName: string, nextEnabled: boolean) => {
      // Snapshot the row's prior `enabled` value AND any active
      // env-progress entry we're about to clear, so we can restore
      // both on a failed save. Without the rollback, a rejected
      // `setEnvProviderEnabled` would leave the panel showing the
      // optimistic state — the user thinks they disabled the
      // provider, but the next agent spawn still picks it up because
      // the DB wasn't actually written.
      const previousEnabled =
        sources?.find((s) => s.plugin_name === pluginName)?.enabled ?? true;
      const previousEnvEntry = !nextEnabled
        ? useAppStore.getState().workspaceEnvironment?.[envProgressKey]
        : undefined;
      const clearedProgress =
        !nextEnabled &&
        previousEnvEntry?.status === "preparing" &&
        previousEnvEntry.current_plugin === pluginName;

      // Optimistic UI: flip the row's `enabled` flag immediately so
      // the toggle visibly switches state regardless of how long the
      // post-toggle refresh takes. Env resolves can run 60-120s on
      // cold direnv/Nix; without the optimistic update the user's
      // click would land in a 60s "did anything happen?" gap before
      // `refresh()` returns and rewrites the row.
      setSources((prev) =>
        prev?.map((s) =>
          s.plugin_name === pluginName ? { ...s, enabled: nextEnabled } : s,
        ) ?? null,
      );
      // If the user is disabling the plugin that's currently resolving
      // mid-flight, clear the per-plugin progress entry so the
      // "Resolving env-X… Ns elapsed" hint disappears immediately. The
      // backend's eventual `Finished` event for the in-flight plugin
      // is idempotent against a cleared current_plugin — it just
      // re-publishes the same "no active plugin" state.
      if (clearedProgress) {
        useAppStore
          .getState()
          .setWorkspaceEnvironmentProgress(envProgressKey, null);
      }
      try {
        await setEnvProviderEnabled(target, pluginName, nextEnabled);
        // Re-fetch sources inline (rather than fire-and-forget
        // `refresh()`) so we can immediately inspect whether the
        // toggle-on revealed a trust error and prompt the user via
        // the modal. The refresh() helper also updates panel state
        // for us, so the toggle reflects reality the moment we return.
        const fresh = await refresh();
        if (nextEnabled && fresh && repoIdForModal) {
          const row = fresh.find((s) => s.plugin_name === pluginName);
          // Only open the modal when the row reports a trust-class
          // error AND the provider's CLI is actually installed.
          // "Unavailable" rows can't be resolved by trust — the user
          // needs to install the tool first, and the modal would be
          // misleading.
          if (row && !row.unavailable && isTrustClassError(row.error)) {
            openTrustModalForPlugin(row);
          }
        }
      } catch (e) {
        // Toggle errors are NOT routed through `setFetchError` — that
        // would blank the whole panel for a single failed row write,
        // which is much worse than the failure itself. The rollback
        // below is the user-visible signal that the click didn't
        // take; we log to console so an unexpected failure is still
        // diagnosable.
        console.error("setEnvProviderEnabled failed:", e);
        // Roll back the optimistic flip — the persistence call failed,
        // so the panel must reflect the unchanged DB state. If the
        // initial setEnvProviderEnabled threw, refresh() won't have
        // run, and `sources` still carries the optimistic value; if
        // the throw came from refresh() itself, `sources` may have
        // been updated to authoritative pre-toggle state already, and
        // restoring it back to `previousEnabled` is still safe (it
        // matches what the DB has).
        setSources((prev) =>
          prev?.map((s) =>
            s.plugin_name === pluginName
              ? { ...s, enabled: previousEnabled }
              : s,
          ) ?? null,
        );
        if (clearedProgress && previousEnvEntry) {
          // Restore the per-plugin progress entry we optimistically
          // cleared so the user isn't stuck without a spinner for a
          // resolve that's still actually running.
          useAppStore
            .getState()
            .setWorkspaceEnvironmentProgress(
              envProgressKey,
              previousEnvEntry.current_plugin ?? null,
              previousEnvEntry.started_at,
            );
        }
      }
    },
    [
      target,
      refresh,
      repoIdForModal,
      openTrustModalForPlugin,
      envProgressKey,
      sources,
    ],
  );

  // Lazy-load a plugin's per-repo overrides on first expansion. Saves a
  // round trip per plugin until the user actually opens the drawer.
  const ensureOverridesLoaded = useCallback(
    async (pluginName: string) => {
      if (!repoIdForOverrides) return;
      if (overridesLoaded.has(pluginName)) return;
      try {
        const overrides = await getClaudettePluginRepoSettings(
          repoIdForOverrides,
          pluginName,
        );
        setRepoOverrides((prev) => ({ ...prev, [pluginName]: overrides }));
        setOverridesLoaded((prev) => {
          const next = new Set(prev);
          next.add(pluginName);
          return next;
        });
      } catch {
        // Best-effort — the form falls back to manifest defaults if
        // we can't load the per-repo overrides, and the next mount
        // will retry.
      }
    },
    [repoIdForOverrides, overridesLoaded],
  );

  const toggleExpanded = useCallback(
    (name: string) => {
      setExpanded((prev) => {
        const next = new Set(prev);
        if (next.has(name)) {
          next.delete(name);
        } else {
          next.add(name);
          // Lazy-load per-repo override values for the plugin's
          // settings form on first open.
          void ensureOverridesLoaded(name);
        }
        return next;
      });
    },
    [ensureOverridesLoaded],
  );

  const handleSettingChange = useCallback(
    async (pluginName: string, key: string, value: unknown) => {
      if (!repoIdForOverrides) return;
      try {
        await setClaudettePluginRepoSetting(
          repoIdForOverrides,
          pluginName,
          key,
          value,
        );
        // Optimistic update — match RepoEnvProviderSettings semantics:
        // `null` means "use global default", drop the key from the
        // override map so the form falls back to the global value.
        setRepoOverrides((prev) => {
          const nextPlugin = { ...(prev[pluginName] ?? {}) };
          if (value === null) {
            delete nextPlugin[key];
          } else {
            nextPlugin[key] = value;
          }
          return { ...prev, [pluginName]: nextPlugin };
        });
      } catch (e) {
        setFetchError(String(e));
      }
    },
    [repoIdForOverrides],
  );

  if (fetchError) {
    return (
      <div className={styles.mcpError} role="alert">
        {t("env_panel_load_failed", { error: fetchError })}
      </div>
    );
  }

  // Only show the blanking "Loading…" in the edge case where BOTH the
  // placeholder-list fetch and the resolve fetch are still pending —
  // otherwise the placeholder rows let the user see + toggle providers
  // immediately.
  if (loading && sources === null) {
    return <div className={styles.settingDescription}>{t("env_panel_loading")}</div>;
  }

  if (!sources || sources.length === 0) {
    return (
      <div className={styles.settingDescription}>
        {t("env_panel_none_installed")}
      </div>
    );
  }

  return (
    <>
      <div className={styles.settingDescription}>
        <SafeTrans
          i18nKey="env_panel_description"
          ns="settings"
          values={{
            kind: target.kind === "repo"
              ? t("env_panel_kind_repo")
              : t("env_panel_kind_workspace"),
          }}
          components={{ code: <code /> }}
        />
      </div>

      {envProgress?.status === "preparing" && envProgress.current_plugin && (
        <div
          className={styles.settingDescription}
          role="status"
          aria-live="polite"
        >
          {/* Cold flakes (use_flake / nix print-dev-env) routinely run
              60–120s on first hit. Without this inline hint, the
              disabled toggles + tooltip ("Resolving environment
              providers…") look indistinguishable from a hang — the
              user reported exactly that mismatch. Surfacing the
              active plugin + elapsed counter mirrors the sidebar's
              loading hint so the same data shows up wherever a
              resolve is visible. */}
          <SafeTrans
            i18nKey="env_panel_resolving"
            ns="settings"
            values={{ plugin: envProgress.current_plugin, seconds: elapsedSec }}
            components={{ strong: <strong /> }}
          />
          {elapsedSec > 30 && (
            <> · {t("env_panel_cold_flakes")}</>
          )}
        </div>
      )}

      <div className={styles.mcpList}>
        {sources.map((source) => {
          // `unavailable` is a system-capability state — the plugin's
          // CLI isn't on PATH, so there is no error to expand and the
          // toggle is meaningless until the user installs the tool.
          const hasError =
            source.enabled &&
            !source.unavailable &&
            !!source.error &&
            source.error !== "disabled" &&
            source.error !== CODE_BLOCKED;
          const trustError = hasError && isTrustClassError(source.error);
          const isOpen = expanded.has(source.plugin_name);
          // Treat the toggle as locked-off while unavailable: visually
          // off, non-actionable, and tooltip points at the fix
          // (install the missing CLI, then restart Claudette to
          // re-probe PATH). The per-repo `enabled` setting is left
          // untouched so the user's intent survives the install +
          // restart cycle without forcing them to re-toggle.
          //
          // We intentionally do NOT gate the toggle on `!resolvedOnce`:
          // a slow provider (cold direnv/Nix can run 60-120s) is
          // exactly the case where a user wants to disable it, and
          // the placeholder rows from the registry fetch already
          // reflect the persisted enable state with reasonable
          // accuracy. Backend `set_env_provider_enabled` is safe to
          // call mid-resolve — it persists + invalidates the cache —
          // and `prepare_workspace_environment` re-evicts on
          // completion to defend against the in-flight `export`'s
          // late `cache.put`.
          const toggleOn = source.enabled && !source.unavailable;
          const toggleDisabled = source.unavailable;
          const toggleTitle = source.unavailable
            ? unavailableTooltip(t, source.plugin_name)
            : undefined;
          // Show the inline Settings drawer only when:
          //   1. We're in repo mode (per-repo overrides only make
          //      sense scoped to a repository).
          //   2. The plugin is globally enabled — disabled plugins
          //      won't run regardless of any per-repo override, so
          //      surfacing the form would mislead the user.
          //   3. The manifest declares at least one user-facing
          //      setting; otherwise there's nothing to render.
          const info = pluginInfo[source.plugin_name];
          const showSettings =
            !!repoIdForOverrides &&
            !!info &&
            info.enabled &&
            info.settings_schema.length > 0;
          // Non-trust errors get an inline "Details" disclosure — the
          // modal isn't the right surface for broken TOML / flake
          // eval failures, and there's no canned fix to offer.
          const showDetails = hasError && !trustError;
          return (
            <div key={source.plugin_name}>
              <div
                className={styles.mcpRow}
                style={{
                  // Category-colored leading bar — distinguishes
                  // direnv/mise/nix/dotenv at a glance independently
                  // of the status dot's state color. Third-party
                  // providers receive a best-effort stable slot (E–H)
                  // via FNV-1a hash; collisions across many third-party
                  // providers are expected but the same name always
                  // lands in the same slot across launches.
                  borderLeft: `3px solid ${envProviderCategoryColor(source.plugin_name)}`,
                  paddingLeft: "var(--space-2)",
                }}
              >
                <div className={styles.mcpInfo}>
                  <span
                    className={styles.mcpStatusDot}
                    style={{ background: stateColor(source) }}
                    title={stateBadge(t, source)}
                  />
                  <span
                    className={`${styles.mcpName} ${!source.enabled || source.unavailable ? styles.mcpNameDisabled : ""}`}
                  >
                    {source.display_name}
                  </span>
                  <span
                    className={styles.mcpBadge}
                    title={
                      source.unavailable
                        ? unavailableTooltip(t, source.plugin_name)
                        : undefined
                    }
                  >
                    {stateBadge(t, source)}
                  </span>
                  {source.enabled &&
                    !source.unavailable &&
                    source.detected &&
                    !source.error && (
                      <span className={styles.settingDescription}>
                        {t("env_panel_vars", { count: source.vars_contributed })}
                        {source.evaluated_at_ms > 0 && (
                          <> · {formatRelativeTime(t, source.evaluated_at_ms)}</>
                        )}
                      </span>
                    )}
                </div>
                <div className={styles.mcpActions}>
                  {/* Trust-class error → primary action opens the
                      shared EnvTrustModal. Same UX whether the error
                      was surfaced by a failing workspace prepare or by
                      toggling a provider back on with a stale untrust
                      state. We only surface the button when we have a
                      repo_id to scope the trust decision to (every
                      target normally does; the guard is for safety). */}
                  {trustError && repoIdForModal && (
                    <button
                      type="button"
                      className={styles.envDetailsBtn}
                      onClick={() => openTrustModalForPlugin(source)}
                      title={t("env_panel_resolve_tooltip")}
                    >
                      {t("env_panel_resolve")}
                    </button>
                  )}
                  {(showSettings || showDetails) && (
                    <button
                      type="button"
                      className={styles.envDetailsBtn}
                      onClick={() => toggleExpanded(source.plugin_name)}
                      aria-expanded={isOpen}
                    >
                      {isOpen
                        ? t("env_panel_hide")
                        : showSettings
                          ? t("env_panel_settings")
                          : t("env_panel_details")}
                    </button>
                  )}
                  <button
                    type="button"
                    className={`${styles.mcpToggle} ${toggleOn ? styles.mcpToggleOn : ""}`}
                    onClick={() =>
                      handleToggle(source.plugin_name, !source.enabled)
                    }
                    role="switch"
                    aria-checked={toggleOn}
                    aria-label={toggleOn
                      ? t("env_panel_toggle_disable", { name: source.display_name })
                      : t("env_panel_toggle_enable", { name: source.display_name })}
                    disabled={toggleDisabled}
                    title={toggleTitle}
                  >
                    <span className={styles.mcpToggleKnob} />
                  </button>
                </div>
              </div>
              {isOpen && showDetails && (
                <ErrorDisclosure error={source.error!} />
              )}
              {isOpen && showSettings && (
                <ProviderSettingsDrawer
                  schema={info!.settings_schema}
                  globalValues={info!.setting_values}
                  overrides={repoOverrides[source.plugin_name] ?? {}}
                  onChange={(key, value) =>
                    handleSettingChange(source.plugin_name, key, value)
                  }
                />
              )}
            </div>
          );
        })}
      </div>

      <div className={styles.buttonRow}>
        <button
          type="button"
          className={styles.iconBtn}
          onClick={handleReloadAll}
          disabled={loading}
        >
          {loading ? t("env_panel_reloading") : t("env_panel_reload")}
        </button>
      </div>
    </>
  );
}

/**
 * Inline drawer that renders a plugin's manifest settings as a form
 * scoped to one repository. Each input shows the per-repo override
 * when present, falling back to the global value Claudette would
 * otherwise apply (so the user always sees what would actually take
 * effect). A "Use global default" affordance appears next to any
 * field with an active per-repo override and clears it on click.
 *
 * Lives next to EnvPanel rather than as a standalone settings page
 * so each provider's status, enable toggle, and config knobs sit in
 * one card — Repo Settings used to render this list as a separate
 * "Env provider overrides" section beneath the Environment status,
 * which duplicated the provider list and confused which scope each
 * toggle controlled.
 */
/**
 * Inline raw-error disclosure for non-trust env-provider failures
 * (broken TOML, flake eval errors, etc.). The Copy button reuses the
 * shared `useCopyToClipboard` hook so the user can paste the full
 * stderr into a bug report without selecting + copy-pasting from the
 * `<pre>`. Trust-class errors route through `EnvTrustModal` instead;
 * the modal has its own raw-error disclosure with a copy affordance.
 */
function ErrorDisclosure({ error }: { error: string }) {
  const { t } = useTranslation("settings");
  const { copied, copy } = useCopyToClipboard();
  return (
    <div className={styles.envErrorDisclosure}>
      <pre className={styles.envErrorPre}>{error}</pre>
      <button
        type="button"
        className={styles.envErrorCopyBtn}
        onClick={() => void copy(error)}
        title={t("env_panel_copy_tooltip")}
      >
        {copied ? t("env_panel_copied") : t("env_panel_copy")}
      </button>
    </div>
  );
}

function ProviderSettingsDrawer({
  schema,
  globalValues,
  overrides,
  onChange,
}: {
  schema: PluginSettingField[];
  globalValues: Record<string, unknown>;
  overrides: Record<string, unknown>;
  onChange: (key: string, value: unknown) => void;
}) {
  const { t } = useTranslation("settings");
  return (
    <div className={styles.envSettingsDrawer}>
      {schema.map((field) => {
        const overrideValue = overrides[field.key];
        const overridden = overrideValue !== undefined;
        // When no override exists, show the global value so the user
        // can see what the workspace would inherit; when overridden,
        // show the override value so editing it is direct.
        const displayValue = overridden
          ? overrideValue
          : globalValues[field.key];
        return (
          <div
            key={field.key}
            className={
              overridden
                ? `${styles.envSettingsField} ${styles.envSettingsFieldOverridden}`
                : styles.envSettingsField
            }
          >
            <PluginSettingInput
              field={field}
              value={displayValue}
              onChange={(value) => onChange(field.key, value)}
            />
            {overridden && (
              <button
                type="button"
                className={styles.envSettingsClearBtn}
                onClick={() => onChange(field.key, null)}
                title={t("env_panel_clear_override_tooltip")}
              >
                {t("env_panel_use_global_default")}
              </button>
            )}
          </div>
        );
      })}
    </div>
  );
}
