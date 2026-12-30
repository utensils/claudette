import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Icon } from "../../ui";
import { useAppStore } from "../../../stores/useAppStore";
import { useUnsavedEditor } from "../../../hooks/useUnsavedEditor";
import { getRecipeForNewFactory, updateFactorySettings } from "../../../services/tauri";
import { factoryErrorCode, factoryErrorMessage } from "../../../utils/factoryError";
import type { Factory, Recipe, RecipeSource } from "../../../types/factory";
import { Modal } from "../../modals/Modal";
import { RecipeEditor } from "./RecipeEditor";
import { RecipeTemplatesBar } from "./RecipeTemplatesBar";
import { cloneRecipe, sameRecipe } from "./recipeModel";
import { useRecipeIssues } from "./useRecipeIssues";
import styles from "./RecipeEditor.module.css";

interface RecipeDrawerProps {
  factory: Factory;
  onClose: () => void;
}

/** Where `recipe` matches what a new factory in the repository would get, if it does. */
type Origin = RecipeSource | "custom" | null;

/**
 * Full-height drawer to edit a factory's recipe. The draft is a copy taken
 * when the drawer opens: a `factory-updated` event never overwrites what is
 * being typed. Save sends exactly the edited recipe through
 * `update_factory_settings`, and the backend decides whether it is allowed
 * (an archived factory refuses; its code is shown). It applies to runs
 * planned after the save; agents already running keep their settings.
 */
export function RecipeDrawer({ factory, onClose }: RecipeDrawerProps) {
  const { t } = useTranslation("factoryRecipe");
  const statusFromSnapshot = useAppStore((s) => s.statusByFactory[factory.id]?.status);
  const status = statusFromSnapshot ?? factory.status;
  const archived = status === "archived";

  const [baseline, setBaseline] = useState<Recipe>(factory.recipe);
  // Unsaved edits left when the drawer was last closed on this factory.
  const [restored] = useState<Recipe | null>(() => {
    const kept = useAppStore.getState().recipeDrafts[factory.id];
    return kept && !sameRecipe(kept, factory.recipe) ? kept : null;
  });
  const [draft, setDraft] = useState<Recipe>(() => cloneRecipe(restored ?? factory.recipe));
  // The Lua script the draft was last loaded with: the factory's, or an applied template's.
  const [loadedLua, setLoadedLua] = useState(() =>
    restored ? useAppStore.getState().recipeDraftLoadedLua[factory.id] : factory.recipe.workflow_lua,
  );
  // The factory's recipe as this drawer last accepted it (opened on, saved, or reloaded).
  const [seen, setSeen] = useState<Recipe>(factory.recipe);
  // True from a save until the factory row has been refreshed, while `factory` still lags it.
  const [refreshing, setRefreshing] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const [confirmClose, setConfirmClose] = useState(false);
  const [origin, setOrigin] = useState<Origin>(null);
  const closeRef = useRef<HTMLButtonElement>(null);

  const dirty = !sameRecipe(draft, baseline);
  useUnsavedEditor(dirty);
  const live = useRecipeIssues(draft, factory.repository_id, loadedLua);
  const changedElsewhere = !refreshing && !saving && !sameRecipe(factory.recipe, seen);
  const canSave = dirty && live.ok && !saving && !archived && !changedElsewhere;

  // Keep unsaved edits when the drawer goes away (another factory is shown);
  // closing through "Discard and close" or discarding drops them.
  const latest = useRef({ draft, baseline, loadedLua, discard: false });
  latest.current.draft = draft;
  latest.current.baseline = baseline;
  latest.current.loadedLua = loadedLua;
  const factoryId = factory.id;
  useEffect(
    () => () => {
      const { draft: d, baseline: b, loadedLua: lua, discard } = latest.current;
      useAppStore
        .getState()
        .setRecipeDraft(factoryId, !discard && !sameRecipe(d, b) ? d : null, lua);
    },
    [factoryId],
  );
  // While the drawer is open the draft is here, and the kept one is outdated.
  useEffect(() => useAppStore.getState().setRecipeDraft(factoryId, null), [factoryId]);

  useEffect(() => {
    closeRef.current?.focus();
  }, []);

  // Where the recipe came from is not stored with the factory: say so when it
  // still equals what a new factory in this repository would start from.
  useEffect(() => {
    let cancelled = false;
    getRecipeForNewFactory(factory.repository_id)
      .then((value) => {
        if (!cancelled) setOrigin(sameRecipe(value.recipe, baseline) ? value.source : "custom");
      })
      .catch(() => {
        if (!cancelled) setOrigin(null);
      });
    return () => {
      cancelled = true;
    };
  }, [factory.repository_id, baseline]);

  const requestClose = () => {
    if (dirty) setConfirmClose(true);
    else onClose();
  };

  const edit = (next: Recipe) => {
    setDraft(next);
    setSaved(false);
    setError(null);
  };

  /** Replace the draft with a recipe that was not written here. */
  const load = (next: Recipe) => {
    edit(next);
    setLoadedLua(next.workflow_lua);
  };

  const save = async () => {
    if (!canSave) return;
    setSaving(true);
    setError(null);
    try {
      const updated = await updateFactorySettings(factory.id, { recipe: draft });
      setRefreshing(true);
      setBaseline(updated.recipe);
      setSeen(updated.recipe);
      setDraft(cloneRecipe(updated.recipe));
      setLoadedLua(updated.recipe.workflow_lua);
      setSaved(true);
    } catch (err) {
      const code = factoryErrorCode(err);
      setError(code ? `${factoryErrorMessage(err)} (${code})` : factoryErrorMessage(err));
      setSaving(false);
      return;
    }
    setSaving(false);
    try {
      await useAppStore.getState().handleFactoryUpdated({ factory_id: factory.id });
    } catch {
      // The save went through; the next factory-updated event refreshes the view.
    }
    setRefreshing(false);
  };

  const reload = () => {
    setBaseline(factory.recipe);
    setSeen(factory.recipe);
    setDraft(cloneRecipe(factory.recipe));
    setLoadedLua(factory.recipe.workflow_lua);
    setSaved(false);
    setError(null);
  };

  const discardAndClose = () => {
    latest.current.discard = true;
    onClose();
  };

  return (
    // A wide modal, not a drawer over the board; Escape and a click outside both ask first when dirty.
    <Modal title={t("drawer.title", { name: factory.name })} onClose={requestClose} wide>
      <div className={styles.drawer} data-testid="recipe-drawer">
        <header className={styles.drawerHead}>
          <div className={styles.drawerTitleBlock}>
            <p className={styles.hint}>{t("drawer.applies_later")}</p>
            {origin && (
              <p className={styles.hint} data-field="drawer.origin">
                {t(`drawer.origin_${origin}`)}
              </p>
            )}
          </div>
          <button
            ref={closeRef}
            type="button"
            className={styles.iconBtn}
            data-field="drawer.close"
            onClick={requestClose}
            aria-label={t("drawer.close")}
            title={t("drawer.close")}
          >
            <Icon name="close" size={16} />
          </button>
        </header>

        <div className={styles.drawerBody}>
          {restored && (
            <p className={styles.hint} role="status" data-field="drawer.restored">
              {t("drawer.restored")}
            </p>
          )}
          {changedElsewhere && (
            <div className={styles.warning} role="alert" data-field="drawer.changed">
              <span>{t("drawer.changed_elsewhere")}</span>{" "}
              <button type="button" className={styles.btn} data-field="drawer.reload" onClick={reload}>
                {t("drawer.reload")}
              </button>
            </div>
          )}
          {archived && (
            <p className={styles.warning} role="status">
              {t("drawer.archived")}
            </p>
          )}
          <RecipeTemplatesBar
            recipe={draft}
            onApply={load}
            canSaveTemplate={live.ok}
            readOnly={archived || saving}
          />
          <RecipeEditor
            recipe={draft}
            onChange={edit}
            issues={live.issues}
            problems={live.problems}
            repositoryId={factory.repository_id}
            factoryId={factory.id}
            readOnly={archived || saving}
          />
        </div>

        <footer className={styles.drawerFoot}>
          <div className={styles.footStatus} aria-live="polite">
            {live.error && (
              <span className={styles.issue} role="alert">
                {t("drawer.validation_error", { message: live.error })}
              </span>
            )}
            {!live.error && live.pending && dirty && <span className={styles.hint}>{t("drawer.checking")}</span>}
            {!live.error && !live.pending && !live.ok && dirty && (
              <span className={styles.issue}>{t("drawer.fix_issues")}</span>
            )}
            {saved && !dirty && <span className={styles.hint}>{t("drawer.saved")}</span>}
            {dirty && !confirmClose && <span className={styles.hint}>{t("drawer.unsaved")}</span>}
            {error && (
              <span className={styles.issue} role="alert">
                {error}
              </span>
            )}
          </div>
          {confirmClose ? (
            <div className={styles.footActions}>
              <button type="button" className={styles.btnDanger} data-field="drawer.discard-close" onClick={discardAndClose}>
                {t("drawer.discard_close")}
              </button>
              <button type="button" className={styles.btn} onClick={() => setConfirmClose(false)}>
                {t("drawer.keep_editing")}
              </button>
            </div>
          ) : (
            <div className={styles.footActions}>
              <button
                type="button"
                className={styles.btn}
                data-field="drawer.export"
                onClick={() => {
                  onClose();
                  useAppStore.getState().openModal("exportBundle", {
                    selection: {
                      inline_recipe: { name: `${factory.name} recipe`, recipe: draft },
                    },
                  });
                }}
              >
                {t("drawer.export", "Export")}
              </button>
              <button
                type="button"
                className={styles.btn}
                data-field="drawer.discard"
                disabled={!dirty || saving}
                onClick={() => {
                  latest.current.discard = false;
                  load(cloneRecipe(baseline));
                }}
              >
                {t("drawer.discard")}
              </button>
              <button
                type="button"
                className={styles.btnPrimary}
                data-field="drawer.save"
                disabled={!canSave}
                onClick={() => void save()}
              >
                {saving ? t("drawer.saving") : t("drawer.save")}
              </button>
            </div>
          )}
        </footer>
      </div>
    </Modal>
  );
}
