import type { StateCreator } from "zustand";
import {
  getFactory,
  getFactoryInsights,
  getFactoryStatus,
  getFactoryUsage,
  listFactories,
  listFactoryRuns,
  listFactoryTasks,
} from "../../services/tauri";
import { factoryErrorMessage } from "../../utils/factoryError";
import type {
  Factory,
  FactoryInsights,
  FactoryRun,
  FactoryStatusSnapshot,
  FactoryTask,
  FactoryUpdatedPayload,
  FactoryUsage,
  Recipe,
} from "../../types/factory";
import type { AppState } from "../useAppStore";

export interface FactorySlice {
  factories: Factory[];
  tasksByFactory: Record<string, FactoryTask[]>;
  runsByFactory: Record<string, FactoryRun[]>;
  /** Error from the last `loadFactories`, cleared when one succeeds. */
  factoriesError: string | null;
  /** Error from the last `loadFactory` per factory id, cleared when one
   *  for that factory succeeds. */
  factoryErrors: Record<string, string>;
  /** Re-read the factory list. A failed load keeps the previous list. */
  loadFactories: () => Promise<void>;
  /** Re-read one factory with its tasks and runs. A factory that no longer
   *  exists is dropped from every map. A response that lands after a newer
   *  load for the same factory was started is discarded. */
  loadFactory: (factoryId: string) => Promise<void>;
  /** Board snapshot per factory, from `get_factory_status`. */
  statusByFactory: Record<string, FactoryStatusSnapshot>;
  /** Spend and token totals per factory, from `get_factory_usage`. */
  usageByFactory: Record<string, FactoryUsage>;
  /** Error from the last snapshot or usage load per factory id. */
  statusErrors: Record<string, string>;
  /** Error from the last usage load per factory id, cleared when one
   *  succeeds. The previous figures are kept either way. */
  usageErrors: Record<string, string>;
  /** UI-only: which tab a lead workspace shows. Never persisted; a factory
   *  without an entry shows the board. */
  factoryViewTab: Record<string, FactoryViewTab>;
  setFactoryViewTab: (factoryId: string, tab: FactoryViewTab) => void;
  /** UI-only: a task another tab asked the board to open; the board takes it and clears it. */
  requestedTaskByFactory: Record<string, string>;
  /** Switch to the board with this task's drawer open. */
  openFactoryTask: (factoryId: string, taskId: string) => void;
  clearRequestedTask: (factoryId: string) => void;
  /** UI-only: a recipe being edited in a factory's recipe drawer, kept while
   *  the drawer is closed or another factory is shown. Never persisted; an
   *  entry is removed when its edits are saved or discarded. */
  recipeDrafts: Record<string, Recipe>;
  /** The Lua script each of `recipeDrafts` was last loaded with. */
  recipeDraftLoadedLua: Record<string, string | null | undefined>;
  setRecipeDraft: (factoryId: string, recipe: Recipe | null, loadedLua?: string | null) => void;
  /** Re-read one factory's board snapshot. A response that lands after a
   *  newer request for the same factory was started is discarded. */
  loadFactoryStatus: (factoryId: string) => Promise<void>;
  /** Re-read one factory's usage totals, with the same stale-response rule. */
  loadFactoryUsage: (factoryId: string) => Promise<void>;
  /** Per-run and per-hour spend and the timeline, from
   *  `get_factory_insights`; loaded once the Tracks or Dashboard tab opens. */
  insightsByFactory: Record<string, FactoryInsights>;
  /** Error from the last insights load per factory id. */
  insightsErrors: Record<string, string>;
  /** Re-read one factory's insights, with the same stale-response rule. */
  loadFactoryInsights: (factoryId: string) => Promise<void>;
  /** Re-read everything the UI shows for one factory right now: the row,
   *  tasks and runs (sidebar, drawer) plus, once the board has been opened,
   *  the snapshot and usage, and while Tracks or Dashboard is showing, the
   *  insights. */
  handleFactoryUpdated: (payload: FactoryUpdatedPayload) => Promise<void>;
  /** The `factory-updated` listener's entry point: coalesces bursts of
   *  events per factory into one `handleFactoryUpdated` after
   *  {@link FACTORY_REFRESH_DEBOUNCE_MS} of quiet. Factories do not delay
   *  each other. */
  scheduleFactoryRefresh: (payload: FactoryUpdatedPayload) => void;
}

/** The factory view's tabs, in tab-strip order. */
export const FACTORY_VIEW_TABS = ["overview", "board", "tracks", "dashboard", "chat"] as const;
export type FactoryViewTab = (typeof FACTORY_VIEW_TABS)[number];

/** Quiet period before a burst of `factory-updated` events refreshes the UI. */
export const FACTORY_REFRESH_DEBOUNCE_MS = 300;

function without<T>(map: Record<string, T>, key: string): Record<string, T> {
  if (!(key in map)) return map;
  const next = { ...map };
  delete next[key];
  return next;
}

const message = factoryErrorMessage;

export const createFactorySlice: StateCreator<AppState, [], [], FactorySlice> = (
  set,
  get,
) => {
  const requests = new Map<string, symbol>();
  const statusRequests = new Map<string, symbol>();
  const usageRequests = new Map<string, symbol>();
  const insightsRequests = new Map<string, symbol>();
  const refreshTimers = new Map<string, ReturnType<typeof setTimeout>>();
  let listRequest: symbol | null = null;
  // Every write `loadFactory` makes to `factories` gets a sequence number,
  // so a list snapshot taken before that write cannot undo it.
  let writeSeq = 0;
  const lastWrite = new Map<string, number>();

  return {
    factories: [],
    tasksByFactory: {},
    runsByFactory: {},
    factoriesError: null,
    factoryErrors: {},
    statusByFactory: {},
    usageByFactory: {},
    statusErrors: {},
    factoryViewTab: {},
    requestedTaskByFactory: {},
    insightsByFactory: {},
    insightsErrors: {},
    usageErrors: {},
    recipeDrafts: {},
    recipeDraftLoadedLua: {},
    setRecipeDraft: (factoryId, recipe, loadedLua) =>
      set((s) => {
        if (recipe === null) {
          if (!(factoryId in s.recipeDrafts)) return s;
          return {
            recipeDrafts: without(s.recipeDrafts, factoryId),
            recipeDraftLoadedLua: without(s.recipeDraftLoadedLua, factoryId),
          };
        }
        return {
          recipeDrafts: { ...s.recipeDrafts, [factoryId]: recipe },
          recipeDraftLoadedLua: { ...s.recipeDraftLoadedLua, [factoryId]: loadedLua },
        };
      }),

    setFactoryViewTab: (factoryId, tab) =>
      set((s) => ({ factoryViewTab: { ...s.factoryViewTab, [factoryId]: tab } })),
    openFactoryTask: (factoryId, taskId) =>
      set((s) => ({
        factoryViewTab: { ...s.factoryViewTab, [factoryId]: "board" },
        requestedTaskByFactory: { ...s.requestedTaskByFactory, [factoryId]: taskId },
      })),
    clearRequestedTask: (factoryId) =>
      set((s) => {
        const { [factoryId]: _drop, ...rest } = s.requestedTaskByFactory;
        return { requestedTaskByFactory: rest };
      }),

    loadFactoryStatus: async (factoryId) => {
      const token = Symbol();
      statusRequests.set(factoryId, token);
      try {
        const snapshot = await getFactoryStatus(factoryId);
        if (statusRequests.get(factoryId) !== token) return;
        set((s) => ({
          statusByFactory: { ...s.statusByFactory, [factoryId]: snapshot },
          statusErrors: without(s.statusErrors, factoryId),
        }));
      } catch (err) {
        if (statusRequests.get(factoryId) === token) {
          set((s) => ({
            statusErrors: { ...s.statusErrors, [factoryId]: message(err) },
          }));
        }
      } finally {
        if (statusRequests.get(factoryId) === token) statusRequests.delete(factoryId);
      }
    },

    loadFactoryUsage: async (factoryId) => {
      const token = Symbol();
      usageRequests.set(factoryId, token);
      try {
        const usage = await getFactoryUsage(factoryId);
        if (usageRequests.get(factoryId) !== token) return;
        set((s) => ({
          usageByFactory: { ...s.usageByFactory, [factoryId]: usage },
          usageErrors: without(s.usageErrors, factoryId),
        }));
      } catch (err) {
        // Spend is secondary: the snapshot carries its own total, so a
        // failed usage read keeps the previous figures. The error is kept
        // apart from `statusErrors` so the board does not show it; the
        // dashboard, which needs usage, does.
        if (usageRequests.get(factoryId) === token) {
          set((s) => ({ usageErrors: { ...s.usageErrors, [factoryId]: message(err) } }));
        }
      } finally {
        if (usageRequests.get(factoryId) === token) usageRequests.delete(factoryId);
      }
    },

    loadFactoryInsights: async (factoryId) => {
      const token = Symbol();
      insightsRequests.set(factoryId, token);
      try {
        const insights = await getFactoryInsights(factoryId);
        if (insightsRequests.get(factoryId) !== token) return;
        set((s) => ({
          insightsByFactory: { ...s.insightsByFactory, [factoryId]: insights },
          insightsErrors: without(s.insightsErrors, factoryId),
        }));
      } catch (err) {
        if (insightsRequests.get(factoryId) === token) {
          set((s) => ({
            insightsErrors: { ...s.insightsErrors, [factoryId]: message(err) },
          }));
        }
      } finally {
        if (insightsRequests.get(factoryId) === token) insightsRequests.delete(factoryId);
      }
    },

    loadFactories: async () => {
      const token = Symbol();
      listRequest = token;
      const startedAt = writeSeq;
      try {
        const listed = await listFactories();
        if (listRequest !== token || !Array.isArray(listed)) return;
        set((s) => {
          const newer = (id: string) => (lastWrite.get(id) ?? -1) > startedAt;
          const current = new Map(s.factories.map((f) => [f.id, f]));
          // A row `loadFactory` wrote or dropped after this snapshot was
          // requested keeps its newer state.
          const factories = listed.flatMap((f) => {
            if (!newer(f.id)) return [f];
            const fresh = current.get(f.id);
            return fresh ? [fresh] : [];
          });
          const listedIds = new Set(listed.map((f) => f.id));
          for (const f of s.factories) {
            if (!listedIds.has(f.id) && newer(f.id)) factories.push(f);
          }
          return { factories, factoriesError: null };
        });
      } catch (err) {
        if (listRequest === token) set({ factoriesError: message(err) });
      }
    },

    loadFactory: async (factoryId) => {
      const token = Symbol();
      requests.set(factoryId, token);
      try {
        const [factory, tasks, runs] = await Promise.all([
          getFactory(factoryId),
          listFactoryTasks(factoryId),
          listFactoryRuns(factoryId),
        ]);
        if (requests.get(factoryId) !== token) return;
        lastWrite.set(factoryId, ++writeSeq);
        if (!factory) {
          set((s) => ({
            factories: s.factories.filter((f) => f.id !== factoryId),
            tasksByFactory: without(s.tasksByFactory, factoryId),
            runsByFactory: without(s.runsByFactory, factoryId),
            factoryErrors: without(s.factoryErrors, factoryId),
            statusByFactory: without(s.statusByFactory, factoryId),
            usageByFactory: without(s.usageByFactory, factoryId),
            statusErrors: without(s.statusErrors, factoryId),
            insightsByFactory: without(s.insightsByFactory, factoryId),
            insightsErrors: without(s.insightsErrors, factoryId),
            usageErrors: without(s.usageErrors, factoryId),
          }));
          return;
        }
        set((s) => {
          const index = s.factories.findIndex((f) => f.id === factoryId);
          const factories =
            index === -1
              ? [...s.factories, factory]
              : s.factories.map((f, i) => (i === index ? factory : f));
          return {
            factories,
            tasksByFactory: { ...s.tasksByFactory, [factoryId]: tasks },
            runsByFactory: { ...s.runsByFactory, [factoryId]: runs },
            factoryErrors: without(s.factoryErrors, factoryId),
          };
        });
      } catch (err) {
        if (requests.get(factoryId) === token) {
          set((s) => ({
            factoryErrors: { ...s.factoryErrors, [factoryId]: message(err) },
          }));
        }
      } finally {
        if (requests.get(factoryId) === token) requests.delete(factoryId);
      }
    },

    handleFactoryUpdated: async (payload) => {
      const id = payload.factory_id;
      const state = get();
      const work: Promise<void>[] = [state.loadFactory(id)];
      if (id in state.statusByFactory || id in state.statusErrors) {
        work.push(state.loadFactoryStatus(id), state.loadFactoryUsage(id));
      }
      // Insights feed only the Tracks and Dashboard tabs: refresh them only
      // while one of those is showing for this factory. A hidden tab
      // reloads when it is shown again.
      const tab = state.factoryViewTab[id];
      const showing =
        (tab === "tracks" || tab === "dashboard") &&
        state.factories.some((f) => f.id === id && f.lead_workspace_id === state.selectedWorkspaceId);
      if (showing && (id in state.insightsByFactory || id in state.insightsErrors)) {
        work.push(state.loadFactoryInsights(id));
      }
      await Promise.all(work);
    },

    scheduleFactoryRefresh: (payload) => {
      const id = payload.factory_id;
      const pending = refreshTimers.get(id);
      if (pending !== undefined) clearTimeout(pending);
      refreshTimers.set(
        id,
        setTimeout(() => {
          refreshTimers.delete(id);
          void get().handleFactoryUpdated(payload);
        }, FACTORY_REFRESH_DEBOUNCE_MS),
      );
    },
  };
};
