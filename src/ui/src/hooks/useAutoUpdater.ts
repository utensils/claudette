import i18n from "../i18n";
import { useEffect } from "react";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useAppStore, type AppState } from "../stores/useAppStore";
import { isAgentBusy } from "../utils/agentStatus";
import { hasUnsavedWork } from "../utils/unsavedWork";
import { syncWindowWork } from "./useWindowWork";
import {
  checkForUpdatesWithChannel,
  installPendingUpdate,
  getAppSetting,
  setAppSetting,
  type UpdateChannel,
} from "../services/tauri";

const CHECK_INTERVAL_MS = 30 * 60 * 1000; // 30 minutes
/** When an update that was held just now looks again. A later save or discard
 *  is noticed at once. */
const HELD_RETRY_MS = 5_000;

export type UpdateCheckResult = "available" | "up-to-date" | "error";

/** Check the updater endpoint for the active channel and update Zustand state. */
export async function checkForUpdate(): Promise<UpdateCheckResult> {
  const channel = useAppStore.getState().updateChannel;
  try {
    const update = await checkForUpdatesWithChannel(channel);
    if (update) {
      useAppStore.getState().setUpdateAvailable(true, update.version);
      return "available";
    } else {
      useAppStore.getState().setUpdateAvailable(false, null);
      return "up-to-date";
    }
  } catch (e) {
    console.error("[updater] Check failed:", e);
    return "error";
  }
}

/** Install when somebody asks for it. They are asked first if that loses
 *  changes. */
export function installNow(): Promise<void> {
  return install(false);
}

async function install(automatic: boolean): Promise<void> {
  const store = useAppStore.getState();
  if (store.updateDownloading) return;
  if (!store.updateAvailable) return;

  store.setUpdateDownloading(true);
  store.setUpdateProgress(0);

  try {
    // The app decides by what it was told, so tell it of the last change.
    await syncWindowWork();
    // Restarts the app, or comes back when there are unsaved changes.
    await installPendingUpdate(automatic);
    const s = useAppStore.getState();
    s.setUpdateDownloading(false);
    s.setUpdateProgress(0);
    if (automatic) {
      s.setUpdateInstallWhenIdle(true);
      window.setTimeout(installIfReady, HELD_RETRY_MS);
    }
  } catch (e) {
    console.error("[updater] Install failed:", e);
    const s = useAppStore.getState();
    s.setUpdateDownloading(false);
    s.setUpdateProgress(0);
    s.setUpdateError(String(e));
  }
}

const agentsRun = (s: AppState) => s.workspaces.some((ws) => isAgentBusy(ws.agent_status));

/** The update installs by itself now: it was asked to, and nothing is lost. */
const isReady = (s: AppState) =>
  s.updateInstallWhenIdle && s.updateAvailable && !agentsRun(s) && !hasUnsavedWork(s);

/** Only unsaved changes keep the update from installing by itself. */
export const waitsForSaving = (s: AppState) =>
  s.updateInstallWhenIdle &&
  s.updateAvailable &&
  !s.updateDownloading &&
  !agentsRun(s) &&
  hasUnsavedWork(s);

function installIfReady() {
  if (isReady(useAppStore.getState())) void install(true);
}

/**
 * User-initiated retry after a failed install. The Rust side `take()`s the
 * pending update on the previous attempt, so we must re-run the check to
 * repopulate it before another install can succeed. Also un-dismiss the
 * banner and clear install-when-idle — otherwise a retry triggered from the
 * error banner would run invisibly, since clearing the error in a dismissed
 * state causes UpdateBanner to render nothing.
 */
export async function retryInstall(): Promise<void> {
  const store = useAppStore.getState();
  store.setUpdateError(null);
  store.setUpdateDismissed(false);
  store.setUpdateInstallWhenIdle(false);

  const result = await checkForUpdate();
  if (result === "error") {
    useAppStore
      .getState()
      .setUpdateError(i18n.t("modals:update_check_failed"));
    return;
  }
  if (result === "available") await installNow();
}

export function installWhenIdle(): void {
  const state = useAppStore.getState();
  if (!agentsRun(state) && !hasUnsavedWork(state)) {
    void install(true);
    return;
  }
  state.setUpdateInstallWhenIdle(true);
  state.setUpdateDismissed(true);
}

export function dismiss(): void {
  useAppStore.getState().setUpdateDismissed(true);
}

/**
 * Apply a channel change: persist it, update store state, and trigger a fresh
 * check against the new endpoint. Used by the Settings UI and the
 * Nightly-confirmation modal.
 */
export async function applyUpdateChannel(channel: UpdateChannel): Promise<void> {
  await setAppSetting("update_channel", channel);
  useAppStore.getState().setUpdateChannel(channel);
  // Don't await — the banner state will update when the check returns.
  checkForUpdate();
}

/** Read the persisted channel into the store. Returns the resolved channel. */
export async function loadUpdateChannel(): Promise<UpdateChannel> {
  let channel: UpdateChannel = "stable";
  try {
    const stored = await getAppSetting("update_channel");
    if (stored === "nightly") channel = "nightly";
  } catch (e) {
    console.error("[updater] Failed to load update_channel setting:", e);
  }
  // Set even when channel matches the default — this resets cached state and
  // ensures the store reflects the persisted value before the first check.
  useAppStore.getState().setUpdateChannel(channel);
  return channel;
}

export function useAutoUpdater() {
  const ready = useAppStore(isReady);

  // Subscribe to the Rust-side download progress event.
  useEffect(() => {
    let cancelled = false;
    let unlisten: UnlistenFn | undefined;
    listen<number>("updater://progress", (event) => {
      useAppStore.getState().setUpdateProgress(event.payload);
    })
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      })
      .catch((e) => {
        console.error("[updater] Failed to subscribe to progress events:", e);
      });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  // Load persisted channel, then start the check loop. Loading first avoids a
  // wasted check against the default ("stable") before the persisted ("nightly")
  // arrives.
  useEffect(() => {
    if (import.meta.env.DEV) return;
    let intervalId: number | undefined;
    let cancelled = false;
    loadUpdateChannel().then(() => {
      if (cancelled) return;
      checkForUpdate();
      intervalId = window.setInterval(checkForUpdate, CHECK_INTERVAL_MS);
    });
    return () => {
      cancelled = true;
      if (intervalId !== undefined) window.clearInterval(intervalId);
    };
  }, []);

  useEffect(() => {
    if (ready) void install(true);
  }, [ready]);
}
