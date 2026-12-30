import type { FactoryBlueprint } from "../../../types/bundle";
import type { SetupFactorySheetData } from "../../modals/SetupFactorySheet";

/** What an imported blueprint fills in on the setup sheet, or an empty plan when the file has none. */
export function blueprintSetupData(bp: FactoryBlueprint): SetupFactorySheetData {
  return {
    name: bp.name,
    goal: bp.goal,
    maxWorkers: bp.max_workers,
    budgetUsd: bp.budget_usd ?? null,
    deliveryMode: bp.delivery_mode,
    permissions: bp.permissions,
    recipe: bp.recipe,
    tasks: bp.tasks ?? [],
  };
}
