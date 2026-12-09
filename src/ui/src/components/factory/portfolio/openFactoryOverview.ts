import { useAppStore } from "../../../stores/useAppStore";
import { openFactoryBoard } from "../openFactory";

/** Select a factory's lead workspace with its Overview tab showing. A
 *  factory the sidebar has not loaded yet is read first; one that no longer
 *  exists is left alone. */
export async function openFactoryOverview(factoryId: string): Promise<void> {
  let factory = useAppStore.getState().factories.find((f) => f.id === factoryId);
  if (!factory) {
    await useAppStore.getState().loadFactory(factoryId);
    factory = useAppStore.getState().factories.find((f) => f.id === factoryId);
  }
  if (!factory) return;
  await openFactoryBoard(factory);
  useAppStore.getState().setFactoryViewTab(factoryId, "overview");
}
