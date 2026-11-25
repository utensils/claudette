import type { StateCreator } from "zustand";
import {
  getFactory,
  listFactories,
  listFactoryRuns,
  listFactoryTasks,
} from "../../services/tauri";
import type {
  Factory,
  FactoryRun,
  FactoryTask,
  FactoryUpdatedPayload,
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
  /** Hook point for the `factory-updated` Tauri event. */
  handleFactoryUpdated: (payload: FactoryUpdatedPayload) => Promise<void>;
}

function without<T>(map: Record<string, T>, key: string): Record<string, T> {
  if (!(key in map)) return map;
  const next = { ...map };
  delete next[key];
  return next;
}

function message(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

export const createFactorySlice: StateCreator<AppState, [], [], FactorySlice> = (
  set,
  get,
) => {
  const requests = new Map<string, symbol>();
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

    handleFactoryUpdated: (payload) => get().loadFactory(payload.factory_id),
  };
};
