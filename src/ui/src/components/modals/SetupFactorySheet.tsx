import { lazy, Suspense, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import {
  createFactory,
  factorySetupEstimate,
  getRecipeForNewFactory,
  validateFactorySetup,
} from "../../services/tauri";
import { useUnsavedEditor } from "../../hooks/useUnsavedEditor";
import { factoryErrorMessage } from "../../utils/factoryError";
import type {
  DeliveryMode,
  Estimate,
  Factory,
  FactoryPermissions,
  NewFactoryRecipe,
  ProposedTask,
  Recipe,
  SetupIssue,
} from "../../types/factory";
import { Button, Icon, SegmentedControl } from "../ui";
import { openFactoryBoard } from "../factory/openFactory";
import { promptProblemText, recipeIssueText } from "../factory/recipe/recipeIssueText";
import { sameRecipe } from "../factory/recipe/recipeModel";
import { blockingIssues } from "../factory/recipe/recipeIssues";
import { useRecipeIssues } from "../factory/recipe/useRecipeIssues";
import { PlanStep } from "../factory/start/PlanStep";
import {
  type DraftTask,
  NO_PERMISSIONS,
  PERMISSION_KEYS,
  SETUP_STEPS,
  type SetupForm,
  type SetupStep,
  askBefore,
  buildSetupInput,
  draftFromProposed,
  firstBlockedStep,
  issuesForStep,
  isRisky,
  keptTasks,
} from "../factory/start/setupModel";
import { Modal } from "./Modal";
import shared from "./shared.module.css";
import styles from "./SetupFactorySheet.module.css";

export { recipeIssueText };

// The editor pulls in the model registry and effort lists; load it when first shown.
const RecipeCustomizer = lazy(() =>
  import("../factory/recipe/RecipeCustomizer").then((m) => ({ default: m.RecipeCustomizer })),
);

const DEFAULT_WORKERS = 3;
const EMPTY_RECIPE: Recipe = { roles: [], guidance: "" };

type RecipeState =
  | { kind: "loading" }
  | { kind: "error"; message: string }
  | { kind: "ready"; value: NewFactoryRecipe };

/** What opens the sheet: every field is optional, each entry point fills what it knows. */
export interface SetupFactorySheetData {
  repoId?: string;
  goal?: string;
  name?: string;
  sourceChatSessionId?: string;
  proposalId?: string;
  tasks?: ProposedTask[];
  maxWorkers?: number | null;
  budgetUsd?: number | null;
  deliveryMode?: DeliveryMode | null;
  permissions?: FactoryPermissions;
  recipe?: Recipe;
}

function readData(raw: Record<string, unknown>): SetupFactorySheetData {
  const str = (k: string) => (typeof raw[k] === "string" && raw[k] ? (raw[k] as string) : undefined);
  const deliveryMode =
    raw.deliveryMode === "per_task_pr" || raw.deliveryMode === "integration_branch"
      ? raw.deliveryMode
      : null;
  const permissions =
    raw.permissions && typeof raw.permissions === "object"
      ? (raw.permissions as FactoryPermissions)
      : undefined;
  const recipe =
    raw.recipe && typeof raw.recipe === "object" && Array.isArray((raw.recipe as Recipe).roles)
      ? (raw.recipe as Recipe)
      : undefined;
  return {
    repoId: str("repoId"),
    goal: str("goal"),
    name: str("name"),
    sourceChatSessionId: str("sourceChatSessionId"),
    proposalId: str("proposalId"),
    tasks: Array.isArray(raw.tasks) ? (raw.tasks as ProposedTask[]) : undefined,
    maxWorkers: typeof raw.maxWorkers === "number" ? raw.maxWorkers : null,
    budgetUsd: typeof raw.budgetUsd === "number" ? raw.budgetUsd : null,
    deliveryMode,
    permissions,
    recipe,
  };
}

/**
 * "Set up factory": the one sheet every way in lands on (menu, palette,
 * `/factory`, an agent's proposal). Goal, Plan and Guardrails; "Save as
 * draft" creates it paused, "Start factory" starts it. Rules come from core
 * (`validate_factory_setup`); only parsing of numbers happens here.
 */
export function SetupFactorySheet() {
  const { t } = useTranslation("factory");
  const { t: tStart } = useTranslation("factoryStart");
  const { t: tRecipe } = useTranslation("factoryRecipe");
  const { t: tLoop } = useTranslation("factoryLoop");
  const closeModal = useAppStore((s) => s.closeModal);
  const modalData = useAppStore((s) => s.modalData);
  const repositories = useAppStore((s) => s.repositories);
  const sessionsByWorkspace = useAppStore((s) => s.sessionsByWorkspace);

  const data = useMemo(() => readData(modalData), [modalData]);
  const localRepos = repositories.filter((r) => !r.remote_connection_id);
  const [repoId, setRepoId] = useState<string>(() => {
    const s = useAppStore.getState();
    const fromSelection = s.workspaces.find((w) => w.id === s.selectedWorkspaceId)?.repository_id;
    return data.repoId ?? fromSelection ?? localRepos[0]?.id ?? "";
  });
  const [step, setStep] = useState<SetupStep>("goal");
  const [name, setName] = useState(data.name ?? "");
  const [goal, setGoal] = useState(data.goal ?? "");
  const [tasks, setTasks] = useState<DraftTask[]>(() =>
    data.tasks ? draftFromProposed(data.tasks) : [],
  );
  const [workers, setWorkers] = useState<string | null>(
    data.maxWorkers != null ? String(data.maxWorkers) : null,
  );
  const [budget, setBudget] = useState(
    data.budgetUsd != null ? String(data.budgetUsd) : "",
  );
  const [deliveryMode, setDeliveryMode] = useState<DeliveryMode | null>(
    data.deliveryMode ?? null,
  );
  const [integrationBranch, setIntegrationBranch] = useState("");
  const [permissions, setPermissions] = useState<FactoryPermissions>(
    data.permissions ?? NO_PERMISSIONS,
  );
  const [recipe, setRecipe] = useState<RecipeState>({ kind: "loading" });
  // The recipe as edited here; `null` while it is still what the backend resolved.
  const [edited, setEdited] = useState<Recipe | null>(data.recipe ?? null);
  // The template or default applied here, if any: what the recipe was last loaded from.
  const [applied, setApplied] = useState<Recipe | null>(null);
  const [customizing, setCustomizing] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [issues, setIssues] = useState<SetupIssue[]>([]);
  const [estimate, setEstimate] = useState<{ value: Estimate | null; settled: boolean }>({
    value: null,
    settled: false,
  });

  const sourceChatTitle = useMemo(() => {
    if (!data.sourceChatSessionId) return null;
    for (const list of Object.values(sessionsByWorkspace)) {
      const hit = list.find((s) => s.id === data.sourceChatSessionId);
      if (hit) return hit.name;
    }
    return null;
  }, [data.sourceChatSessionId, sessionsByWorkspace]);

  useEffect(() => {
    if (!repoId) return;
    let cancelled = false;
    setRecipe({ kind: "loading" });
    setEdited(data.recipe ?? null);
    setApplied(null);
    setCustomizing(false);
    setDeliveryMode(data.deliveryMode ?? null);
    setIntegrationBranch("");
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
  }, [repoId, data.recipe, data.deliveryMode]);

  const ready = recipe.kind === "ready" ? recipe.value : null;
  const effectiveRecipe: Recipe = edited ?? ready?.recipe ?? EMPTY_RECIPE;
  const entered = JSON.stringify([
    name,
    goal,
    tasks,
    workers,
    budget,
    deliveryMode,
    integrationBranch,
    permissions,
  ]);
  // What the sheet opened with is still in the chat or proposal it came from.
  const [opened] = useState(entered);
  const openedRecipe = data.recipe ?? ready?.recipe;
  useUnsavedEditor(
    entered !== opened ||
      (edited !== null && !!openedRecipe && !sameRecipe(edited, openedRecipe)),
  );
  // Until the recipe is edited the backend's own verdict (`ready.issues`) stands.
  const loadedLua = (applied ?? data.recipe ?? ready?.recipe)?.workflow_lua;
  const live = useRecipeIssues(effectiveRecipe, repoId || null, loadedLua, {
    enabled: edited !== null,
  });
  const recipeIssues = edited !== null ? live.issues : (ready?.issues ?? []);
  const problems = edited !== null ? live.problems : [];
  // A warning (a repo review override, an unknown key) is shown but never blocks.
  const blocking = blockingIssues(recipeIssues);
  const warnings = recipeIssues.filter((i) => !blocking.includes(i));
  const recipeBlocked = edited !== null && !live.ok;
  const defaultWorkers = ready?.max_workers ?? null;
  const effectiveDeliveryMode: DeliveryMode = deliveryMode ?? ready?.delivery_mode ?? "per_task_pr";
  const shownWorkers = workers ?? String(defaultWorkers ?? DEFAULT_WORKERS);
  const workersNumber = Number.isInteger(Number(shownWorkers)) && Number(shownWorkers) >= 1
    ? Number(shownWorkers)
    : DEFAULT_WORKERS;
  const canSubmit = !submitting && !!repoId && !!ready && blocking.length === 0 && !recipeBlocked;

  const taskCount = keptTasks(tasks).length;
  const riskyCount = keptTasks(tasks).filter(isRisky).length;
  useEffect(() => {
    if (step !== "plan" || !repoId) return;
    let cancelled = false;
    setEstimate({ value: null, settled: false });
    factorySetupEstimate(repoId, taskCount, riskyCount, workersNumber)
      .then((value) => {
        if (!cancelled) setEstimate({ value, settled: true });
      })
      .catch(() => {
        if (!cancelled) setEstimate({ value: null, settled: true });
      });
    return () => {
      cancelled = true;
    };
  }, [step, repoId, taskCount, riskyCount, workersNumber]);

  const form = (): SetupForm => ({
    repositoryId: repoId,
    name,
    goal,
    tasks,
    workers,
    defaultWorkers,
    budget,
    deliveryMode: effectiveDeliveryMode,
    integrationBranch,
    permissions,
    recipe: effectiveRecipe,
    sourceChatSessionId: data.sourceChatSessionId,
    proposalId: data.proposalId,
  });

  /**
   * Ask core about the setup and hold at the first step up to `upTo` with a
   * problem. Recipe problems come from the recipe checks instead (core
   * cannot tell a warning from an error there).
   */
  const check = async (upTo: SetupStep, start: boolean): Promise<boolean> => {
    setError(null);
    const built = buildSetupInput(form(), start);
    if (!built.ok) {
      setStep("guardrails");
      setError(built.field === "max_workers" ? t("create.error_workers") : t("create.error_budget"));
      return false;
    }
    let found: SetupIssue[];
    try {
      found = (await validateFactorySetup(built.input)).filter((i) => i.field !== "recipe");
    } catch (err) {
      setError(factoryErrorMessage(err));
      return false;
    }
    setIssues(found);
    const blockedAt = firstBlockedStep(found, upTo);
    if (blockedAt) {
      setStep(blockedAt);
      return false;
    }
    return true;
  };

  const goNext = async () => {
    if (submitting) return;
    setSubmitting(true);
    const ok = await check(step, true);
    setSubmitting(false);
    if (!ok) return;
    const at = SETUP_STEPS.indexOf(step);
    setStep(SETUP_STEPS[Math.min(at + 1, SETUP_STEPS.length - 1)]);
  };

  const finish = async (start: boolean) => {
    if (!ready || !canSubmit) return;
    setSubmitting(true);
    try {
      if (!(await check("guardrails", start))) {
        setSubmitting(false);
        return;
      }
      const built = buildSetupInput(form(), start);
      if (!built.ok) {
        setSubmitting(false);
        return;
      }
      const factory: Factory = await createFactory(built.input);
      closeModal();
      await openFactoryBoard(factory);
      useAppStore.getState().setFactoryViewTab(factory.id, "overview");
    } catch (err) {
      setError(factoryErrorMessage(err));
      setSubmitting(false);
    }
  };

  const last = step === "guardrails";
  const stepIndex = SETUP_STEPS.indexOf(step);
  const repoName = localRepos.find((r) => r.id === repoId)?.name;
  const stepIssues = issuesForStep(issues, step);
  // Each issue line has an id, and an input whose field the issue names points at it.
  const issueLineId = (i: number) => `setup-issue-${i}`;
  const describedBy = (field: string): string | undefined => {
    const ids = issues.flatMap((x, i) => (x.field === field ? [issueLineId(i)] : []));
    return ids.length > 0 ? ids.join(" ") : undefined;
  };
  const taskIssueIds: Record<string, string> = {};
  keptTasks(tasks).forEach((row, k) => {
    const ids = issues.flatMap((x, i) =>
      x.field === `tasks[${k}]` || x.field.startsWith(`tasks[${k}].`) ? [issueLineId(i)] : [],
    );
    if (ids.length > 0) taskIssueIds[row.key] = ids.join(" ");
  });

  return (
    <Modal title={tStart("title")} onClose={submitting ? () => {} : closeModal} wide bodyScroll>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (last) void finish(true);
          else void goNext();
        }}
      >
        <ol className={styles.steps} aria-label={tStart("steps_aria")}>
          {SETUP_STEPS.map((id, i) => {
            const state = i < stepIndex ? "done" : i === stepIndex ? "current" : "upcoming";
            return (
              <li
                key={id}
                className={`${styles.step} ${state === "current" ? styles.stepCurrent : ""} ${state === "done" ? styles.stepDone : ""}`}
                aria-current={state === "current" ? "step" : undefined}
                data-state={state}
              >
                <span className={styles.stepNum}>
                  {state === "done" ? <Icon name="check" size={12} /> : i + 1}
                </span>
                {tStart(`step.${id}`)}
              </li>
            );
          })}
        </ol>

        {step === "goal" && (
          <>
            {(repoName || sourceChatTitle) && (
              <p className={styles.context}>
                {[repoName, sourceChatTitle ? tStart("from_chat", { title: sourceChatTitle }) : null]
                  .filter(Boolean)
                  .join(" · ")}
              </p>
            )}
            <div className={shared.field}>
              <label className={shared.label} htmlFor="factory-project">
                {t("create.project")}
              </label>
              <select
                id="factory-project"
                aria-describedby={describedBy("repository_id")}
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
                aria-describedby={describedBy("name")}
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
                aria-describedby={describedBy("goal")}
                className={shared.input}
                rows={4}
                value={goal}
                onChange={(e) => setGoal(e.target.value)}
                disabled={submitting}
              />
              <div className={shared.smallHint}>{t("create.goal_hint")}</div>
            </div>
          </>
        )}

        {step === "plan" && (
          <PlanStep
            tasks={tasks}
            onChange={setTasks}
            disabled={submitting}
            estimate={estimate.value}
            estimateSettled={estimate.settled}
            workers={workersNumber}
            ask={askBefore(permissions)}
            deliveryMode={effectiveDeliveryMode}
            onOpenGuardrails={() => setStep("guardrails")}
            issueIds={taskIssueIds}
          />
        )}

        {last && (
          <>
            <div className={styles.rowFields}>
              <div className={shared.field}>
                <label className={shared.label} htmlFor="factory-workers">
                  {t("create.workers")}
                </label>
                <input
                  id="factory-workers"
                  aria-describedby={describedBy("max_workers")}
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
                  aria-describedby={describedBy("budget_usd")}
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

            <div className={shared.field}>
              <span className={shared.label} id="factory-delivery-label">
                {t("create.delivery")}
              </span>
              <SegmentedControl<DeliveryMode>
                aria-labelledby="factory-delivery-label"
                value={effectiveDeliveryMode}
                onChange={(next) => setDeliveryMode(next)}
                options={[
                  {
                    value: "per_task_pr",
                    label: t("create.delivery_per_task_pr"),
                    disabled: submitting,
                  },
                  {
                    value: "integration_branch",
                    label: t("create.delivery_integration_branch"),
                    disabled: submitting,
                  },
                ]}
              />
              <div className={shared.smallHint}>
                {t(`create.delivery_${effectiveDeliveryMode}_hint`)}
              </div>
            </div>

            {effectiveDeliveryMode === "integration_branch" && (
              <div className={shared.field}>
                <label className={shared.label} htmlFor="factory-integration-branch">
                  {t("create.integration_branch")}
                </label>
                <input
                  id="factory-integration-branch"
                  aria-describedby={describedBy("integration_branch")}
                  aria-invalid={describedBy("integration_branch") ? true : undefined}
                  className={shared.input}
                  value={integrationBranch}
                  placeholder={t("create.integration_branch_placeholder")}
                  onChange={(e) => setIntegrationBranch(e.target.value)}
                  disabled={submitting}
                />
                <div className={shared.smallHint}>{t("create.integration_branch_hint")}</div>
              </div>
            )}

            <fieldset className={styles.fieldset} disabled={submitting}>
              <legend className={shared.label}>{t("create.permissions")}</legend>
              <div className={shared.smallHint}>{t("create.permissions_hint")}</div>
              {PERMISSION_KEYS.map((key) => (
                <label key={key} className={styles.permission}>
                  <input
                    type="checkbox"
                    checked={permissions[key]}
                    onChange={(e) => setPermissions((p) => ({ ...p, [key]: e.target.checked }))}
                  />
                  <span>
                    <span className={styles.permissionName}>{t(`create.perm_${key}`)}</span>
                    <span className={shared.smallHint}>
                      {t(
                        effectiveDeliveryMode === "integration_branch"
                          ? `create.perm_${key}_integration_hint`
                          : `create.perm_${key}_hint`,
                      )}
                    </span>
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
                  <div className={styles.recipeLine}>
                    <span>
                      {tStart("recipe_line", {
                        source: t(`create.recipe_source_${ready.source}`),
                        count: effectiveRecipe.roles.length,
                      })}
                    </span>
                    <Button
                      size="sm"
                      aria-expanded={customizing}
                      onClick={() => setCustomizing((v) => !v)}
                      disabled={submitting}
                    >
                      {tRecipe(customizing ? "modal.hide" : "modal.customize")}
                    </Button>
                  </div>
                  {edited !== null && (
                    <div className={shared.smallHint}>{tRecipe("modal.edited")}</div>
                  )}
                  {customizing && (
                    <Suspense fallback={null}>
                      <RecipeCustomizer
                        recipe={effectiveRecipe}
                        onChange={setEdited}
                        onLoad={(next) => {
                          setEdited(next);
                          setApplied(next);
                        }}
                        issues={recipeIssues}
                        problems={problems}
                        repositoryId={repoId || null}
                        canSaveTemplate={edited === null ? blocking.length === 0 : live.ok}
                        readOnly={submitting}
                      />
                    </Suspense>
                  )}
                  {(blocking.length > 0 || problems.length > 0) && (
                    <div className={shared.error} role="alert">
                      <div>{t("create.issues")}</div>
                      <ul className={styles.roles}>
                        {blocking.map((issue, i) => (
                          <li key={i}>{recipeIssueText(issue, t, tLoop)}</li>
                        ))}
                        {problems.map((problem, i) => (
                          <li key={`p${i}`}>{promptProblemText(problem, tRecipe)}</li>
                        ))}
                      </ul>
                    </div>
                  )}
                  {warnings.length > 0 && (
                    <ul className={styles.roles} aria-label={tStart("recipe_warnings")}>
                      {warnings.map((issue, i) => (
                        <li key={i}>{recipeIssueText(issue, t, tLoop)}</li>
                      ))}
                    </ul>
                  )}
                  {edited !== null && live.error && (
                    <div className={shared.error} role="alert">
                      {tRecipe("drawer.validation_error", { message: live.error })}
                    </div>
                  )}
                  {edited !== null && live.pending && (
                    <div className={shared.smallHint} role="status">
                      {tRecipe("drawer.checking")}
                    </div>
                  )}
                </>
              )}
            </section>
          </>
        )}

        {stepIssues.length > 0 && (
          <div className={shared.error} role="alert">
            <ul className={styles.roles}>
              {issues.map((issue, i) =>
                stepIssues.includes(issue) ? (
                  <li key={i} id={issueLineId(i)}>
                    {issue.message}
                  </li>
                ) : null,
              )}
            </ul>
          </div>
        )}
        {error && (
          <div className={shared.error} role="alert">
            {error}
          </div>
        )}

        <div className={styles.footer}>
          {stepIndex > 0 ? (
            <Button
              onClick={() => setStep(SETUP_STEPS[stepIndex - 1])}
              disabled={submitting}
            >
              {tStart("back")}
            </Button>
          ) : (
            <Button onClick={closeModal} disabled={submitting}>
              {t("common.cancel")}
            </Button>
          )}
          <span className={styles.footerSpacer} />
          {last ? (
            <>
              <Button onClick={() => void finish(false)} disabled={!canSubmit}>
                {tStart("save_draft")}
              </Button>
              <Button type="submit" variant="primary" disabled={!canSubmit}>
                {submitting ? t("create.creating") : tStart("start")}
              </Button>
            </>
          ) : (
            <Button type="submit" variant="primary" disabled={submitting || !repoId}>
              {tStart("next", { step: tStart(`step.${SETUP_STEPS[stepIndex + 1]}`) })}
            </Button>
          )}
        </div>
      </form>
    </Modal>
  );
}
