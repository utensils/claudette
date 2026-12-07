import type { StateCreator } from "zustand";
import { listSessionAdditionalDirs } from "../../services/tauri/sessionDirs";
import type { AppState } from "../useAppStore";

export interface SessionDirsSlice {
  /** Per-session additional directories added via `/add-dir` or `@add-dir`. */
  sessionAdditionalDirs: Record<string, string[]>;
  setSessionAdditionalDirs: (sessionId: string, dirs: string[]) => void;
  loadSessionAdditionalDirs: (sessionId: string) => Promise<string[]>;
}

export const createSessionDirsSlice: StateCreator<
  AppState,
  [],
  [],
  SessionDirsSlice
> = (set) => ({
  sessionAdditionalDirs: {},
  setSessionAdditionalDirs: (sessionId, dirs) =>
    set((s) => ({
      sessionAdditionalDirs: { ...s.sessionAdditionalDirs, [sessionId]: dirs },
    })),
  loadSessionAdditionalDirs: async (sessionId) => {
    try {
      const dirs = await listSessionAdditionalDirs(sessionId);
      set((s) => ({
        sessionAdditionalDirs: {
          ...s.sessionAdditionalDirs,
          [sessionId]: dirs,
        },
      }));
      return dirs;
    } catch (err) {
      console.error("Failed to load session additional dirs:", err);
      return [];
    }
  },
});
