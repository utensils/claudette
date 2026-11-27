import { useEffect, useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { createFactory, getRecipeForNewFactory } from "../../services/tauri";
import { factoryErrorMessage } from "../../utils/factoryError";
import type {
  FactoryPermissions,
  NewFactoryRecipe,
  NewTaskInput,
  RecipeIssue,
  RecipeRole,
} from "../../types/factory";
import { agentLabel, parseLines } from "../factory/factoryModel";
import { openFactoryBoard } from "../factory/openFactory";
import { Modal } from "./Modal";
import shared from "./shared.module.css";
import styles from "./CreateFactoryModal.module.css";

const PERMISSIONS = [
  "push_branches",
  "open_prs",
  "mark_ready",
  "merge_after_approval",
] as const satisfies readonly (keyof FactoryPermissions)[];

const DEFAULT_WORKERS = 3;

type RecipeState =
  | { kind: "loading" }
  | { kind: "error"; message: string }
  | { kind: "ready"; value: NewFactoryRecipe };

/** One localized line for a validation issue; an unknown kind still reads sensibly. */
export function recipeIssueText(issue: RecipeIssue, t: TFunction<"factory">): string {
  switch (issue.issue) {
    case "duplicate_role_id":
      return t("create.issue_duplicate_role_id", { role: issue.role });
    case "no_lead_role":
      return t("create.issue_no_lead_role");
    case "no_agents":
      return t("create.issue_no_agents", { role: issue.role });
    case "multiple_agents_on_non_review_role":
      return t("create.issue_multiple_agents_on_non_review_role", {
        role: issue.role,
        count: issue.count,
      });
    case "missing_merge":
      return t("create.issue_missing_merge", { role: issue.role });
    case "unknown_permission":
      return t("create.issue_unknown_permission", {
        role: issue.role,
        permission: issue.permission,
      });
    case "unknown_builtin":
      return t("create.issue_unknown_builtin", { role: issue.role, name: issue.name });
    case "zero_timeout":
      return t("create.issue_zero_timeout", { role: issue.role });
    default:
      return t("create.issue_unknown", {
        issue: String((issue as { issue?: unknown }).issue ?? ""),
      });
  }
}

function roleLine(
  role: RecipeRole,
  backends: readonly { id: string; label: string }[],
  t: TFunction<"factory">,
): string {
  const agents = role.agents
    .map((a) => agentLabel(a.backend_id, a.model, backends, t("card.default_agent")))
    .join(", ");
  return t("create.recipe_role", {
    role: role.label || t(`role_kind.${role.kind}`),
    agents: agents || "—",
    permission: role.permission || t("create.recipe_permission_default"),
  });
}

/** "New factory": name, goal, optional tasks, limits, standing permissions and the recipe that will be used. */
export function CreateFactoryModal() {
  const { t } = useTranslation("factory");
  const closeModal = useAppStore((s) => s.closeModal);
  const modalData = useAppStore((s) => s.modalData);
  const repositories = useAppStore((s) => s.repositories);
  const backends = useAppStore((s) => s.agentBackends);

  const localRepos = repositories.filter((r) => !r.remote_connection_id);
  const [repoId, setRepoId] = useState<string>(() => {
    const s = useAppStore.getState();
    const fromData = typeof modalData.repoId === "string" ? modalData.repoId : null;
    const fromSelection = s.workspaces.find((w) => w.id === s.selectedWorkspaceId)?.repository_id;
    return fromData ?? fromSelection ?? localRepos[0]?.id ?? "";
  });
  const [name, setName] = useState("");
  const [goal, setGoal] = useState("");
  const [taskLines, setTaskLines] = useState("");
  const [workers, setWorkers] = useState<string | null>(null);
  const [budget, setBudget] = useState("");
  const [permissions, setPermissions] = useState<FactoryPermissions>({
    push_branches: false,
    open_prs: false,
    mark_ready: false,
    merge_after_approval: false,
  });
  const [recipe, setRecipe] = useState<RecipeState>({ kind: "loading" });
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!repoId) return;
    let cancelled = false;
    setRecipe({ kind: "loading" });
    getRecipeForNewFactory(repoId)
      .then((value) => {
        if (!cancelled) setRecipe({ kind: "ready", value });
      })
      .catch((err) => {
        if (!cancelled) setRecipe({ kind: "error", message: factoryErrorMessage(err) });
      });
    return () => {
      cancelled = true;
    };
  }, [repoId]);

  const ready = recipe.kind === "ready" ? recipe.value : null;
  const issues = ready?.issues ?? [];
  // The recipe response may carry the repo's worker limit; otherwise the
  // field shows 3 and the backend applies the repo's own default when empty.
  const defaultWorkers = ready?.max_workers ?? null;
  const shownWorkers = workers ?? String(defaultWorkers ?? DEFAULT_WORKERS);
  const canSubmit = !submitting && !!repoId && !!ready && issues.length === 0;

  const submit = async () => {
    if (!ready || !canSubmit) return;
    setError(null);
    if (!name.trim()) {
      setError(t("create.error_name"));
      return;
    }
    let maxWorkers: number | null = defaultWorkers;
    if (workers !== null) {
      const n = Number(workers);
      if (!Number.isInteger(n) || n < 1) {
        setError(t("create.error_workers"));
        return;
      }
      maxWorkers = n;
    }
    let budgetUsd: number | null = null;
    if (budget.trim()) {
      const n = Number(budget);
      if (!Number.isFinite(n) || n <= 0) {
        setError(t("create.error_budget"));
        return;
      }
      budgetUsd = n;
    }
    const tasks: NewTaskInput[] = parseLines(taskLines).map((title) => ({
      factory_id: "",
      title,
      spec: "",
      acceptance: [],
      out_of_scope: "",
      risk: null,
      depends_on: [],
      hot_files: [],
    }));
    setSubmitting(true);
    try {
      const factory = await createFactory({
        repository_id: repoId,
        name: name.trim(),
        goal: goal.trim(),
        recipe: ready.recipe,
        max_workers: maxWorkers,
        budget_usd: budgetUsd,
        permissions,
        tasks,
      });
      closeModal();
      await openFactoryBoard(factory);
    } catch (err) {
      setError(factoryErrorMessage(err));
      setSubmitting(false);
    }
  };

  return (
    <Modal title={t("create.title")} onClose={submitting ? () => {} : closeModal} wide bodyScroll>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        <div className={shared.field}>
          <label className={shared.label} htmlFor="factory-project">
            {t("create.project")}
          </label>
          <select
            id="factory-project"
            className={shared.input}
            value={repoId}
            onChange={(e) => setRepoId(e.target.value)}
            disabled={submitting}
          >
            {localRepos.length === 0 && <option value="">{t("create.error_no_project")}</option>}
            {localRepos.map((r) => (
              <option key={r.id} value={r.id}>
                {r.name}
              </option>
            ))}
          </select>
        </div>

        <div className={shared.field}>
          <label className={shared.label} htmlFor="factory-name">
            {t("create.name")}
          </label>
          <input
            id="factory-name"
            className={shared.input}
            value={name}
            onChange={(e) => setName(e.target.value)}
            autoFocus
            disabled={submitting}
          />
          <div className={shared.smallHint}>{t("create.name_hint")}</div>
        </div>

        <div className={shared.field}>
          <label className={shared.label} htmlFor="factory-goal">
            {t("create.goal")}
          </label>
          <textarea
            id="factory-goal"
            className={shared.input}
            rows={3}
            value={goal}
            onChange={(e) => setGoal(e.target.value)}
            disabled={submitting}
          />
          <div className={shared.smallHint}>{t("create.goal_hint")}</div>
        </div>

        <div className={shared.field}>
          <label className={shared.label} htmlFor="factory-tasks">
            {t("create.tasks")}
          </label>
          <textarea
            id="factory-tasks"
            className={shared.input}
            rows={3}
            value={taskLines}
            onChange={(e) => setTaskLines(e.target.value)}
            disabled={submitting}
          />
          <div className={shared.smallHint}>{t("create.tasks_hint")}</div>
        </div>

        <div className={styles.row}>
          <div className={shared.field}>
            <label className={shared.label} htmlFor="factory-workers">
              {t("create.workers")}
            </label>
            <input
              id="factory-workers"
              className={shared.input}
              type="number"
              min={1}
              step={1}
              value={shownWorkers}
              onChange={(e) => setWorkers(e.target.value)}
              disabled={submitting}
            />
            <div className={shared.smallHint}>{t("create.workers_hint")}</div>
          </div>
          <div className={shared.field}>
            <label className={shared.label} htmlFor="factory-budget">
              {t("create.budget")}
            </label>
            <input
              id="factory-budget"
              className={shared.input}
              type="number"
              min={0}
              step="any"
              value={budget}
              onChange={(e) => setBudget(e.target.value)}
              disabled={submitting}
            />
            <div className={shared.smallHint}>{t("create.budget_hint")}</div>
          </div>
        </div>

        <fieldset className={styles.fieldset} disabled={submitting}>
          <legend className={shared.label}>{t("create.permissions")}</legend>
          <div className={shared.smallHint}>{t("create.permissions_hint")}</div>
          {PERMISSIONS.map((key) => (
            <label key={key} className={styles.permission}>
              <input
                type="checkbox"
                checked={permissions[key]}
                onChange={(e) => setPermissions((p) => ({ ...p, [key]: e.target.checked }))}
              />
              <span>
                <span className={styles.permissionName}>{t(`create.perm_${key}`)}</span>
                <span className={shared.smallHint}>{t(`create.perm_${key}_hint`)}</span>
              </span>
            </label>
          ))}
        </fieldset>

        <section className={styles.recipe} aria-label={t("create.recipe")}>
          <div className={shared.label}>{t("create.recipe")}</div>
          {recipe.kind === "loading" && (
            <div className={shared.smallHint} role="status">
              {t("create.recipe_loading")}
            </div>
          )}
          {recipe.kind === "error" && (
            <div className={shared.error} role="alert">
              {t("create.recipe_error", { message: recipe.message })}
            </div>
          )}
          {ready && (
            <>
              <div className={shared.smallHint}>{t(`create.recipe_source_${ready.source}`)}</div>
              <ul className={styles.roles}>
                {ready.recipe.roles.map((role) => (
                  <li key={role.id}>{roleLine(role, backends, t)}</li>
                ))}
              </ul>
              {issues.length > 0 && (
                <div className={shared.error} role="alert">
                  <div>{t("create.issues")}</div>
                  <ul className={styles.roles}>
                    {issues.map((issue, i) => (
                      <li key={i}>{recipeIssueText(issue, t)}</li>
                    ))}
                  </ul>
                </div>
              )}
            </>
          )}
        </section>

        {error && (
          <div className={shared.error} role="alert">
            {error}
          </div>
        )}
        <div className={shared.actions}>
          <button type="button" className={shared.btn} onClick={closeModal} disabled={submitting}>
            {t("common.cancel")}
          </button>
          <button type="submit" className={shared.btnPrimary} disabled={!canSubmit}>
            {submitting ? t("create.creating") : t("create.submit")}
          </button>
        </div>
      </form>
    </Modal>
  );
}
