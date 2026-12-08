import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import type { Recipe, RecipeIssue } from "../../../types/factory";
import type { PromptProblem } from "../../../types/factoryRecipe";
import { previewFactoryPrompt } from "../../../services/tauri";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { useModelRegistry } from "../../chat/useModelRegistry";
import { PermissionAsksSection } from "./PermissionAsksSection";
import { ReviewLoopSection } from "./ReviewLoopSection";
import { RoleEditor, type PreviewState } from "./RoleEditor";
import { promptProblemText, recipeIssueText } from "./recipeIssueText";
import {
  ADDABLE_KINDS,
  isWarningIssue,
  issuesForField,
  reviewRoleIndex,
  newRole,
  updateRole,
  type AddableKind,
  type IssueField,
} from "./recipeModel";
import { useRecipeCatalog } from "./useRecipeCatalog";
import styles from "./RecipeEditor.module.css";

interface RecipeEditorProps {
  recipe: Recipe;
  onChange: (next: Recipe) => void;
  /** The backend's verdict on `recipe` (`useRecipeIssues`). */
  issues: readonly RecipeIssue[];
  problems: readonly PromptProblem[];
  /** The repository whose skills and commands the pickers offer and the preview uses. */
  repositoryId: string | null;
  /** The factory the preview takes its name and standing permissions from. */
  factoryId?: string | null;
  /** Show the recipe but refuse edits. */
  readOnly?: boolean;
}

const FIELDS: IssueField[] = ["recipe", "id", "agents", "merge", "permission", "prompt", "timeout", "loop"];

/** The position of the reviewer an issue is about, when it names one. */
const reviewerOf = (issue: RecipeIssue): number | null => ("reviewer" in issue ? (issue.reviewer ?? null) : null);

/**
 * The editable recipe: its guidance and one editor per role. Controlled:
 * every edit calls `onChange` with a new recipe and nothing is saved here.
 * Model and backend choices come from the composer's model registry, skill
 * and command names from slash-command discovery, and every problem from the
 * backend's validation; none of these lists is kept in this component.
 */
export function RecipeEditor({
  recipe,
  onChange,
  issues,
  problems,
  repositoryId,
  factoryId = null,
  readOnly = false,
}: RecipeEditorProps) {
  const { t } = useTranslation("factoryRecipe");
  const { t: tFactory } = useTranslation("factory");
  const { t: tLoop } = useTranslation("factoryLoop");
  const id = useId();
  const registry = useModelRegistry();
  const catalog = useRecipeCatalog(repositoryId);
  const [newKind, setNewKind] = useState<AddableKind>("implement");
  const [previews, setPreviews] = useState<{
    recipe: Recipe;
    results: Record<string, PreviewState>;
  } | null>(null);

  // A preview describes the recipe it was rendered from: once the recipe changes
  // it is no longer shown (see `results` below).
  const preview = (roleId: string, merge: boolean) => {
    const key = `${roleId}:${merge ? "merge" : "prompt"}`;
    const snapshot = recipe;
    setPreviews((p) => ({
      recipe: snapshot,
      results: { ...(p?.recipe === snapshot ? p.results : {}), [key]: { kind: "loading" } },
    }));
    const done = (state: PreviewState) =>
      setPreviews((p) =>
        p?.recipe === snapshot ? { recipe: snapshot, results: { ...p.results, [key]: state } } : p,
      );
    previewFactoryPrompt(snapshot, roleId, merge, repositoryId, factoryId)
      .then((result) => done({ kind: "ready", preview: result }))
      .catch((err) => done({ kind: "error", message: factoryErrorMessage(err) }));
  };

  const messagesFor = (roleId: string | null): Record<IssueField, string[]> => {
    const out = Object.fromEntries(FIELDS.map((f) => [f, [] as string[]])) as Record<IssueField, string[]>;
    for (const field of FIELDS) {
      out[field] = issuesForField(issues, recipe, roleId, field)
        .filter((i) => !isWarningIssue(i) && reviewerOf(i) === null)
        .map((i) => recipeIssueText(i, tFactory, tLoop));
    }
    for (const p of problems) {
      if (p.role === roleId) out[p.field === "merge" ? "merge" : "prompt"].push(promptProblemText(p, t));
    }
    return out;
  };
  const recipeMessages = messagesFor(null).recipe;
  // Warnings leave the recipe usable: shown, never blocking.
  const warningMessages = issues
    .filter((i) => isWarningIssue(i) && issuesForField(issues, recipe, null, "recipe").includes(i))
    .map((i) => recipeIssueText(i, tFactory, tLoop));
  const reviewerMessagesFor = (roleId: string): Record<number, string[]> => {
    const out: Record<number, string[]> = {};
    for (const issue of issuesForField(issues, recipe, roleId, "agents")) {
      const at = reviewerOf(issue);
      if (at !== null) (out[at] ??= []).push(recipeIssueText(issue, tFactory, tLoop));
    }
    return out;
  };
  const loopRole = reviewRoleIndex(recipe);

  return (
    <fieldset className={styles.editor} disabled={readOnly} data-testid="recipe-editor">
      <legend className={styles.srOnly}>{t("editor.title")}</legend>
      {catalog.error && (
        <p className={styles.warning} role="status">
          {t("editor.catalog_error", { message: catalog.error })}
        </p>
      )}
      {recipeMessages.map((m) => (
        <p key={m} className={styles.issue} role="alert">
          {m}
        </p>
      ))}
      {warningMessages.map((m) => (
        <p key={m} className={styles.warning} role="status" data-field="recipe.warning">
          {m}
        </p>
      ))}
      <div>
        <label className={styles.fieldLabel} htmlFor={`${id}-guidance`}>
          {t("editor.guidance")}
        </label>
        <textarea
          id={`${id}-guidance`}
          className={styles.textarea}
          data-field="guidance"
          rows={3}
          value={recipe.guidance}
          onChange={(e) => onChange({ ...recipe, guidance: e.target.value })}
        />
        <p className={styles.hint}>{t("editor.guidance_hint")}</p>
      </div>

      <PermissionAsksSection
        recipe={recipe}
        onChange={onChange}
        overCeilingCount={issues.filter((i) => i.issue === "lead_command_over_ceiling").length}
      />

      {recipe.roles.map((role, index) => {
        const results = previews?.recipe === recipe ? previews.results : {};
        return (
          <RoleEditor
            key={index}
            role={role}
            registry={registry}
            builtins={catalog.builtins}
            skills={catalog.skills}
            messages={messagesFor(role.id)}
            previews={{
              prompt: results[`${role.id}:prompt`],
              merge: results[`${role.id}:merge`],
            }}
            reviewerMessages={reviewerMessagesFor(role.id)}
            reviewExtra={
              index === loopRole ? (
                <ReviewLoopSection
                  recipe={recipe}
                  role={role}
                  onChange={onChange}
                  registry={registry}
                  repositoryId={repositoryId}
                  errors={issuesForField(issues, recipe, role.id, "loop")
                    .filter((i) => !isWarningIssue(i))
                    .map((i) => recipeIssueText(i, tFactory, tLoop))}
                  warnings={issuesForField(issues, recipe, role.id, "loop")
                    .filter(isWarningIssue)
                    .map((i) => recipeIssueText(i, tFactory, tLoop))}
                />
              ) : undefined
            }
            onPreview={(merge) => preview(role.id, merge)}
            onChange={(next) => onChange(updateRole(recipe, index, next))}
            onRemove={
              role.kind === "lead"
                ? undefined
                : () => onChange({ ...recipe, roles: recipe.roles.filter((_, i) => i !== index) })
            }
          />
        );
      })}

      <div className={styles.addRole}>
        <label className={styles.fieldLabel} htmlFor={`${id}-kind`}>
          {t("editor.add_role_kind")}
        </label>
        <select
          id={`${id}-kind`}
          className={styles.select}
          data-field="add-role.kind"
          value={newKind}
          onChange={(e) => setNewKind(e.target.value as AddableKind)}
        >
          {ADDABLE_KINDS.map((k) => (
            <option key={k} value={k}>
              {t(`kind.${k}`)}
            </option>
          ))}
        </select>
        <button
          type="button"
          className={styles.btn}
          data-field="add-role"
          onClick={() =>
            onChange({
              ...recipe,
              roles: [...recipe.roles, newRole(newKind, t(`editor.new_role_label_${newKind}`), recipe.roles)],
            })
          }
        >
          {t("editor.add_role")}
        </button>
      </div>
    </fieldset>
  );
}
