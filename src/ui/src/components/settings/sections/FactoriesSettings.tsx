import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  deleteFactoryRecipeTemplate,
  getDefaultFactoryRecipe,
  listFactoryRecipeTemplates,
  saveFactoryRecipeTemplate,
} from "../../../services/tauri";
import { factoryErrorCode, factoryErrorMessage } from "../../../utils/factoryError";
import type { ExportSelection } from "../../../types/bundle";
import type { Recipe } from "../../../types/factory";
import type { RecipeTemplate } from "../../../types/factoryRecipe";
import { RecipeEditor } from "../../factory/recipe/RecipeEditor";
import { cloneRecipe } from "../../factory/recipe/recipeModel";
import { useRecipeIssues } from "../../factory/recipe/useRecipeIssues";
import { BundleExportModal } from "../bundle/BundleExportModal";
import { BundleImportModal } from "../bundle/BundleImportModal";
import settings from "../Settings.module.css";
import { FactorySilenceSetting } from "./FactorySilenceSetting";
import styles from "../../factory/recipe/RecipeEditor.module.css";

interface Editing {
  /** The name the template had when editing started; `null` for a new one. */
  original: string | null;
  name: string;
  recipe: Recipe;
}

function TemplateEditor({
  editing,
  onChange,
  onSaved,
  onCancel,
}: {
  editing: Editing;
  onChange: (next: Editing) => void;
  onSaved: (list: RecipeTemplate[]) => void;
  onCancel: () => void;
}) {
  const { t } = useTranslation("factoryRecipe");
  // A template belongs to no project, so its skill and command names cannot be checked here.
  const [loadedLua] = useState(editing.recipe.workflow_lua);
  const live = useRecipeIssues(editing.recipe, null, loadedLua, { checkPrompts: false });
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const name = editing.name.trim();

  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      onSaved(await saveFactoryRecipeTemplate(name, editing.recipe));
    } catch (err) {
      const code = factoryErrorCode(err);
      setError(code ? `${factoryErrorMessage(err)} (${code})` : factoryErrorMessage(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className={styles.templates} data-testid="template-editor">
      <div>
        <label className={styles.fieldLabel} htmlFor="factory-template-name">
          {t("templates.name")}
        </label>
        <input
          id="factory-template-name"
          className={styles.input}
          data-field="settings.name"
          value={editing.name}
          maxLength={80}
          onChange={(e) => onChange({ ...editing, name: e.target.value })}
        />
        {editing.original !== null && name !== editing.original && (
          <p className={styles.hint}>{t("settings.rename_hint", { name: editing.original })}</p>
        )}
      </div>
      <p className={styles.hint} data-field="settings.no_prompt_check">
        {t("settings.no_prompt_check")}
      </p>
      <RecipeEditor
        recipe={editing.recipe}
        onChange={(recipe) => onChange({ ...editing, recipe })}
        issues={live.issues}
        problems={live.problems}
        repositoryId={null}
      />
      <div className={styles.settingsFoot}>
        <button
          type="button"
          className={styles.btnPrimary}
          data-field="settings.save"
          disabled={saving || name === "" || !live.ok}
          onClick={() => void save()}
        >
          {saving ? t("drawer.saving") : t("settings.save")}
        </button>
        <button type="button" className={styles.btn} data-field="settings.cancel" onClick={onCancel}>
          {t("settings.cancel")}
        </button>
        {live.error && (
          <span className={styles.issue} role="alert">
            {t("drawer.validation_error", { message: live.error })}
          </span>
        )}
        {!live.error && live.pending && <span className={styles.hint}>{t("drawer.checking")}</span>}
        {error && (
          <span className={styles.issue} role="alert">
            {error}
          </span>
        )}
      </div>
    </div>
  );
}

/**
 * Settings, "Factories": the app's recipe templates. The first template is
 * the recipe new factories start from in a project whose `.claudette.json`
 * sets none. A factory's own recipe is edited from its header.
 */
export function FactoriesSettings() {
  const { t } = useTranslation("factoryRecipe");
  const { t: tSettings } = useTranslation("settings");
  const [templates, setTemplates] = useState<RecipeTemplate[] | null>(null);
  const [editing, setEditing] = useState<Editing | null>(null);
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [exportInitial, setExportInitial] = useState<ExportSelection | null>(null);
  const [importOpen, setImportOpen] = useState(false);

  const reloadTemplates = () => {
    listFactoryRecipeTemplates()
      .then((list) => setTemplates(list))
      .catch((err) => setError(factoryErrorMessage(err)));
  };

  useEffect(() => {
    let cancelled = false;
    listFactoryRecipeTemplates()
      .then((list) => {
        if (!cancelled) setTemplates(list);
      })
      .catch((err) => {
        if (!cancelled) {
          setTemplates([]);
          setError(factoryErrorMessage(err));
        }
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const startNew = async () => {
    setError(null);
    try {
      setEditing({ original: null, name: "", recipe: await getDefaultFactoryRecipe() });
    } catch (err) {
      setError(factoryErrorMessage(err));
    }
  };

  const remove = async (name: string) => {
    setError(null);
    try {
      setTemplates(await deleteFactoryRecipeTemplate(name));
      setConfirmDelete(null);
    } catch (err) {
      setError(factoryErrorMessage(err));
    }
  };

  return (
    <div className={styles.settingsPage}>
      <h2 className={settings.sectionTitle}>{t("settings.title")}</h2>
      <p className={settings.sectionDescription}>{t("settings.description")}</p>
      <FactorySilenceSetting />
      {error && (
        <p className={styles.issue} role="alert">
          {error}
        </p>
      )}
      {templates && templates.length === 0 && !editing && <p className={styles.hint}>{t("templates.none")}</p>}
      {templates && templates.length > 0 && (
        <ul className={styles.settingsList}>
          {templates.map((tpl, index) => (
            <li key={tpl.name} className={styles.settingsItem} data-template={tpl.name}>
              <span className={styles.templateName}>
                {tpl.name}
                {index === 0 && <span className={styles.badge}>{t("templates.default_badge")}</span>}
                {tpl.recipe.workflow_lua && (
                  <span className={styles.badge}>{t("lua.badge", "Lua policy")}</span>
                )}
              </span>
              <button
                type="button"
                className={styles.btn}
                data-field="settings.edit"
                onClick={() => setEditing({ original: tpl.name, name: tpl.name, recipe: cloneRecipe(tpl.recipe) })}
              >
                {t("settings.edit")}
              </button>
              <button
                type="button"
                className={styles.btn}
                data-field="settings.export"
                onClick={() => setExportInitial({ recipe_template_names: [tpl.name] })}
              >
                {tSettings("bundle_export", "Export")}
              </button>
              {confirmDelete === tpl.name ? (
                <>
                  <button
                    type="button"
                    className={styles.btnDanger}
                    data-field="settings.delete-confirm"
                    onClick={() => void remove(tpl.name)}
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
                  data-field="settings.delete"
                  onClick={() => setConfirmDelete(tpl.name)}
                >
                  {t("templates.delete")}
                </button>
              )}
            </li>
          ))}
        </ul>
      )}
      {templates && templates.length > 0 && <p className={styles.hint}>{t("templates.default_hint")}</p>}
      {editing ? (
        <TemplateEditor
          editing={editing}
          onChange={setEditing}
          onSaved={(list) => {
            setTemplates(list);
            setEditing(null);
          }}
          onCancel={() => setEditing(null)}
        />
      ) : (
        <div className={styles.settingsFoot}>
          <button type="button" className={styles.btn} data-field="settings.new" onClick={() => void startNew()}>
            {t("settings.new")}
          </button>
          <button
            type="button"
            className={styles.btn}
            data-field="settings.import-bundle"
            onClick={() => setImportOpen(true)}
          >
            {tSettings("bundle_import", "Import")}
          </button>
          <button
            type="button"
            className={styles.btn}
            data-field="settings.export-bundle"
            onClick={() =>
              setExportInitial({
                recipe_template_names: (templates ?? []).map((tpl) => tpl.name),
              })
            }
          >
            {tSettings("bundle_export", "Export")}
          </button>
        </div>
      )}

      {exportInitial && (
        <BundleExportModal
          initialSelection={exportInitial}
          onClose={() => setExportInitial(null)}
        />
      )}

      {importOpen && (
        <BundleImportModal
          onClose={() => setImportOpen(false)}
          onImported={() => reloadTemplates()}
        />
      )}
    </div>
  );
}
