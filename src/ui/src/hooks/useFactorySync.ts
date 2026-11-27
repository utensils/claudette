import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { useAppStore } from "../stores/useAppStore";
import { FACTORY_UPDATED_EVENT, type FactoryUpdatedPayload } from "../types/factory";

/**
 * Keeps the factory slice in step with the backend: loads every factory with
 * its tasks and runs once at start (the sidebar nests workers from them), and
 * registers the one `factory-updated` listener. The listener is subscribed
 * before the first read so an update that lands during the load is not lost;
 * bursts of events are coalesced per factory by the slice.
 */
export function useFactorySync() {
  useEffect(() => {
    let disposed = false;
    const unlisten = listen<FactoryUpdatedPayload>(FACTORY_UPDATED_EVENT, ({ payload }) => {
      if (!disposed) useAppStore.getState().scheduleFactoryRefresh(payload);
    });
    unlisten.catch((err) => {
      console.warn("factory-updated listener could not be registered:", err);
    });
    void (async () => {
      await useAppStore.getState().loadFactories();
      if (disposed) return;
      const { factories, loadFactory } = useAppStore.getState();
      // Archived factories are history; their tasks load if one is opened.
      await Promise.all(
        factories.filter((f) => f.status !== "archived").map((f) => loadFactory(f.id)),
      );
    })();
    return () => {
      disposed = true;
      void unlisten.then((fn) => fn(), () => {});
    };
  }, []);
}
