import { useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import type { Recipe } from "../../../types/factory";
import type { RecipeTemplate } from "../../../types/factoryRecipe";
import {
  deleteFactoryRecipeTemplate,
  getDefaultFactoryRecipe,
  listFactoryBuiltinRecipeTemplates,
  listFactoryRecipeTemplates,
  saveFactoryRecipeTemplate,
} from "../../../services/tauri";
import { factoryErrorCode, factoryErrorMessage } from "../../../utils/factoryError";
import { claudetteJson, cloneRecipe } from "./recipeModel";
import styles from "./RecipeEditor.module.css";

interface RecipeTemplatesBarProps {
  recipe: Recipe;
  /** Replace the edited recipe (a template or the default). */
  onApply: (recipe: Recipe) => void;
  /** The edited recipe has nothing left to fix, so it may be saved as a template. */
  canSaveTemplate: boolean;
  /** The recipe may not be edited, so nothing may be applied to it. */
  readOnly?: boolean;
}

/**
 * Templates and shortcuts for the edited recipe: save it as a named app
 * template, apply or delete a template, reset to the built-in default, and
 * copy it as the `.claudette.json` text a repository commits (D7).
 */
export function RecipeTemplatesBar({
  recipe,
  onApply,
  canSaveTemplate,
  readOnly = false,
}: RecipeTemplatesBarProps) {
  const { t } = useTranslation("factoryRecipe");
  const id = useId();
  const [templates, setTemplates] = useState<RecipeTemplate[] | null>(null);
  // Templates the app ships: applied like any other, never the default, never deletable.
  const [builtins, setBuiltins] = useState<RecipeTemplate[]>([]);
  const [name, setName] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let cancelled = false;
    listFactoryRecipeTemplates()
      .then((list) => {
        if (!cancelled) setTemplates(list);
      })
      .catch((err) => {
        if (!cancelled) {
          setTemplates([]);
          setLoadError(factoryErrorMessage(err));
        }
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    let cancelled = false;
    // Optional: an older backend may not serve them, and the saved templates must still show.
    listFactoryBuiltinRecipeTemplates()
      .then((list) => {
        if (!cancelled) setBuiltins(list);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  const run = async (work: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await work();
    } catch (err) {
      const code = factoryErrorCode(err);
      setError(code ? `${factoryErrorMessage(err)} (${code})` : factoryErrorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  const save = () =>
    run(async () => {
      const trimmed = name.trim();
      const replacing = templates?.some((x) => x.name.toLowerCase() === trimmed.toLowerCase());
      setTemplates(await saveFactoryRecipeTemplate(trimmed, recipe));
      setNotice(t(replacing ? "templates.replaced" : "templates.saved", { name: trimmed }));
      setName("");
    });

  const remove = (template: string) =>
    run(async () => {
      setTemplates(await deleteFactoryRecipeTemplate(template));
      setConfirmDelete(null);
      setNotice(t("templates.deleted", { name: template }));
    });

  const reset = () =>
    run(async () => {
      onApply(await getDefaultFactoryRecipe());
      setNotice(t("templates.reset_done"));
    });

  const copy = () =>
    run(async () => {
      await writeText(claudetteJson(recipe));
      setNotice(t("templates.copied"));
    });

  return (
    <section className={styles.templates} aria-label={t("templates.title")}>
      <h3 className={styles.sectionTitle}>{t("templates.title")}</h3>
      <div className={styles.row}>
        <button type="button" className={styles.btn} data-field="templates.reset" onClick={reset} disabled={busy || readOnly}>
          {t("templates.reset")}
        </button>
        <button type="button" className={styles.btn} data-field="templates.copy" onClick={copy} disabled={busy}>
          {t("templates.copy")}
        </button>
      </div>
      <p className={styles.hint}>{t("templates.copy_hint")}</p>

      <div className={styles.row}>
        <div className={styles.agentField}>
          <label className={styles.fieldLabel} htmlFor={`${id}-name`}>
            {t("templates.name")}
          </label>
          <input
            id={`${id}-name`}
            className={styles.input}
            data-field="templates.name"
            value={name}
            onChange={(e) => setName(e.target.value)}
            maxLength={80}
          />
        </div>
        <button
          type="button"
          className={styles.btn}
          data-field="templates.save"
          onClick={save}
          disabled={busy || name.trim() === "" || !canSaveTemplate}
        >
          {t("templates.save")}
        </button>
      </div>
      {!canSaveTemplate && <p className={styles.hint}>{t("templates.save_blocked")}</p>}

      {templates && templates.length > 0 && (
        <ul className={styles.templateList}>
          {templates.map((tpl, index) => (
            <li key={tpl.name} className={styles.templateItem} data-template={tpl.name}>
              <span className={styles.templateName}>
                {tpl.name}
                {index === 0 && <span className={styles.badge}>{t("templates.default_badge")}</span>}
              </span>
              <button
                type="button"
                className={styles.btn}
                data-field="templates.apply"
                onClick={() => {
                  onApply(cloneRecipe(tpl.recipe));
                  setNotice(t("templates.applied", { name: tpl.name }));
                }}
                disabled={busy || readOnly}
              >
                {t("templates.apply")}
              </button>
              {confirmDelete === tpl.name ? (
                <>
                  <button
                    type="button"
                    className={styles.btnDanger}
                    data-field="templates.delete-confirm"
                    onClick={() => remove(tpl.name)}
                    disabled={busy}
                  >
                    {t("templates.delete_confirm")}
                  </button>
                  <button type="button" className={styles.btn} onClick={() => setConfirmDelete(null)}>
                    {t("templates.keep")}
                  </button>
                </>
              ) : (
                <button
                  type="button"
                  className={styles.btn}
                  data-field="templates.delete"
                  onClick={() => setConfirmDelete(tpl.name)}
                  disabled={busy}
                >
                  {t("templates.delete")}
                </button>
              )}
            </li>
          ))}
        </ul>
      )}
      {builtins.length > 0 && (
        <ul className={styles.templateList} aria-label={t("templates.builtin_title")} data-field="templates.builtin-list">
          {builtins.map((tpl) => (
            <li key={tpl.name} className={styles.templateItem} data-template={tpl.name} data-builtin="true">
              <span className={styles.templateName}>
                {tpl.name}
                <span className={styles.badge}>{t("templates.builtin_badge")}</span>
              </span>
              <button
                type="button"
                className={styles.btn}
                data-field="templates.apply-builtin"
                onClick={() => {
                  onApply(cloneRecipe(tpl.recipe));
                  setNotice(t("templates.applied", { name: tpl.name }));
                }}
                disabled={busy || readOnly}
              >
                {t("templates.apply")}
              </button>
            </li>
          ))}
        </ul>
      )}
      {builtins.length > 0 && <p className={styles.hint}>{t("templates.builtin_hint")}</p>}
      {templates && templates.length === 0 && <p className={styles.hint}>{t("templates.none")}</p>}
      {templates && templates.length > 0 && <p className={styles.hint}>{t("templates.default_hint")}</p>}
      {notice && (
        <p className={styles.hint} role="status">
          {notice}
        </p>
      )}
      {loadError && (
        <p className={styles.issue} role="alert">
          {t("templates.load_error", { message: loadError })}
        </p>
      )}
      {error && (
        <p className={styles.issue} role="alert">
          {error}
        </p>
      )}
    </section>
  );
}
