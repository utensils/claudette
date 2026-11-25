import { invoke } from "@tauri-apps/api/core";
import type { Factory, FactoryEvent, FactoryRun, FactoryTask } from "../../types/factory";

export function listFactories(): Promise<Factory[]> {
  return invoke("list_factories");
}

export function getFactory(id: string): Promise<Factory | null> {
  return invoke("get_factory", { id });
}

export function listFactoryTasks(factoryId: string): Promise<FactoryTask[]> {
  return invoke("list_factory_tasks", { factoryId });
}

export function listFactoryRuns(factoryId: string): Promise<FactoryRun[]> {
  return invoke("list_factory_runs", { factoryId });
}

export function listFactoryEvents(factoryId: string): Promise<FactoryEvent[]> {
  return invoke("list_factory_events", { factoryId });
}
