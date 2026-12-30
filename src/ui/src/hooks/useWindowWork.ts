import { useEffect } from "react";
import { reportWindowWork, type WindowWork } from "../services/tauri/windowWork";
import { useAppStore, type AppState } from "../stores/useAppStore";
import { hasUnsavedWork } from "../utils/unsavedWork";

const RETRY_MS = 5_000;

/** The parts of the store that `windowWork` reads. */
const sources = (s: AppState): unknown[] => [
  s.queuedMessages,
  s.sessionsByWorkspace,
  s.unsavedEditors,
  s.workspaces,
  s.fileTabsByWorkspace,
  s.fileBuffers,
  s.recipeDrafts,
  s.factories,
  s.statusByFactory,
];

export function windowWork(state: AppState): WindowWork {
  const hasQueued = (sessionId: string) => (state.queuedMessages[sessionId]?.length ?? 0) > 0;
  return {
    queued_workspaces: Object.entries(state.sessionsByWorkspace)
      .filter(([, sessions]) => sessions.some((s) => hasQueued(s.id)))
      .map(([workspaceId]) => workspaceId)
      .sort(),
    unsaved_changes: hasUnsavedWork(state),
  };
}

/** The last report the app took. A new page has made none, as the app has
 *  forgotten those of the page before. */
let taken = "";
let reports: Promise<void> = Promise.resolve();

/** Resolves once the app knows what the window has now. One report waits for
 *  the one before, so an older one never arrives last. */
export function syncWindowWork(): Promise<void> {
  reports = reports.catch(() => {}).then(reportNow);
  return reports;
}

async function reportNow(): Promise<void> {
  const work = windowWork(useAppStore.getState());
  const text = JSON.stringify(work);
  if (text === taken) return;
  await reportWindowWork(work);
  taken = text;
}

/** Keeps the app's backend informed for as long as the window is open. */
export function useWindowWork() {
  useEffect(() => {
    let retry: number | undefined;
    const sync = () => {
      window.clearTimeout(retry);
      syncWindowWork().catch((e) => {
        console.error("Could not report the window's unfinished work:", e);
        window.clearTimeout(retry);
        retry = window.setTimeout(sync, RETRY_MS);
      });
    };
    sync();
    let seen = sources(useAppStore.getState());
    // The store changes with every word an agent says.
    const unsubscribe = useAppStore.subscribe((state) => {
      const now = sources(state);
      if (now.every((source, i) => source === seen[i])) return;
      seen = now;
      sync();
    });
    return () => {
      window.clearTimeout(retry);
      unsubscribe();
    };
  }, []);
}
