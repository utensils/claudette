import type { FactoryBlueprint } from "../../../types/bundle";
import type { SetupFactorySheetData } from "../../modals/SetupFactorySheet";

/** What an imported blueprint fills in on the setup sheet, with the lists the file leaves out. */
export function blueprintSetupData(bp: FactoryBlueprint): SetupFactorySheetData {
  return {
    name: bp.name,
    goal: bp.goal,
    maxWorkers: bp.max_workers,
    budgetUsd: bp.budget_usd ?? null,
    deliveryMode: bp.delivery_mode,
    permissions: bp.permissions,
    recipe: bp.recipe,
    tasks: (bp.tasks ?? []).map((task) => ({
      title: task.title,
      spec: task.spec,
      risk: task.risk,
      depends_on: task.depends_on ?? [],
      hot_files: task.hot_files ?? [],
      acceptance: task.acceptance ?? [],
      out_of_scope: task.out_of_scope,
      implement_role: task.implement_role,
      review_role: task.review_role,
    })),
  };
}
