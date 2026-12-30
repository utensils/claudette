import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { save } from "@tauri-apps/plugin-dialog";
import { writeText as clipboardWriteText } from "@tauri-apps/plugin-clipboard-manager";
import {
  exportClaudetteBundle,
  listBots,
  listFactories,
  listFactoryRecipeTemplates,
  listWorkflowDefinitions,
  writeBundleFile,
} from "../../../services/tauri";
import type { ListedBot } from "../../../types/bots";
import type { BotRow, ExportSelection, WorkflowRow } from "../../../types/bundle";
import type { Factory } from "../../../types/factory";
import type { RecipeTemplate } from "../../../types/factoryRecipe";
import type { ListedWorkflow } from "../../../types/workflowDefinitions";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { Modal } from "../../modals/Modal";
import { Button, Icon, LoadingLabel } from "../../ui";
import { botRow, workflowRow } from "./exportRows";
import styles from "./BundleModals.module.css";

/** Built field by field, since a row may arrive with its keys in any order. */
const rowKey = (row: BotRow | WorkflowRow) =>
  JSON.stringify(
    "handle" in row
      ? { source: row.source, handle: row.handle, nth: row.nth }
      : { source: row.source, id: row.id, nth: row.nth },
  );

interface BundleExportModalProps {
  initialSelection?: ExportSelection;
  onClose: () => void;
}

export function BundleExportModal({ initialSelection, onClose }: BundleExportModalProps) {
  const { t } = useTranslation("settings");
  const repositoryId = initialSelection?.repository_id ?? null;

  const [loading, setLoading] = useState(true);
  const [bots, setBots] = useState<ListedBot[]>([]);
  const [workflows, setWorkflows] = useState<ListedWorkflow[]>([]);
  const [templates, setTemplates] = useState<RecipeTemplate[]>([]);
  const [factories, setFactories] = useState<Factory[]>([]);

  // Rows are kept as JSON, so that equal ones are one entry of the set.
  const [selectedBots, setSelectedBots] = useState<Set<string>>(
    () => new Set((initialSelection?.bots ?? []).map(rowKey)),
  );
  const [selectedWorkflows, setSelectedWorkflows] = useState<Set<string>>(
    () => new Set((initialSelection?.workflows ?? []).map(rowKey)),
  );
  const [selectedTemplates, setSelectedTemplates] = useState<Set<string>>(
    () => new Set(initialSelection?.recipe_template_names ?? []),
  );
  const [selectedFactories, setSelectedFactories] = useState<Set<string>>(
    () => new Set(initialSelection?.factory_ids ?? []),
  );
  const [includeInline, setIncludeInline] = useState(Boolean(initialSelection?.inline_recipe));

  const [busy, setBusy] = useState(false);
  const [previewJson, setPreviewJson] = useState<string | null>(null);
  const [status, setStatus] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    Promise.all([
      listBots(repositoryId).catch(() => ({ bots: [] as ListedBot[] })),
      listWorkflowDefinitions(repositoryId).catch(() => ({ workflows: [] as ListedWorkflow[] })),
      listFactoryRecipeTemplates().catch(() => [] as RecipeTemplate[]),
      listFactories().catch(() => [] as Factory[]),
    ])
      .then(([botList, wfList, tplList, factoryList]) => {
        if (cancelled) return;
        setBots(botList.bots);
        setWorkflows(wfList.workflows);
        setTemplates(tplList);
        setFactories(factoryList);
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [repositoryId]);

  const totalSelected = useMemo(
    () =>
      selectedBots.size +
      selectedWorkflows.size +
      selectedTemplates.size +
      selectedFactories.size +
      (includeInline && initialSelection?.inline_recipe ? 1 : 0),
    [selectedBots, selectedWorkflows, selectedTemplates, selectedFactories, includeInline, initialSelection],
  );

  const toggle = (setter: React.Dispatch<React.SetStateAction<Set<string>>>, key: string) => {
    setPreviewJson(null);
    setStatus(null);
    setter((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  const pickedBots = Array.from(selectedBots, (key) => JSON.parse(key) as BotRow);
  const pickedWorkflows = Array.from(selectedWorkflows, (key) => JSON.parse(key) as WorkflowRow);

  const buildJson = async (): Promise<string> => {
    return exportClaudetteBundle({
      bots: pickedBots,
      workflows: pickedWorkflows,
      recipe_template_names: Array.from(selectedTemplates),
      factory_ids: Array.from(selectedFactories),
      inline_recipe: includeInline ? (initialSelection?.inline_recipe ?? null) : null,
      repository_id: repositoryId,
    });
  };

  const handleSaveFile = async () => {
    setBusy(true);
    setError(null);
    setStatus(null);
    try {
      const json = await buildJson();
      const defaultName =
        totalSelected === 1
          ? `${
              pickedBots[0]?.handle ??
              pickedWorkflows[0]?.id ??
              Array.from(selectedTemplates)[0] ??
              initialSelection?.inline_recipe?.name ??
              "claudette-export"
            }`
              .toLowerCase()
              .replace(/[^a-z0-9._-]+/g, "-") + ".claudette.json"
          : "claudette-bundle.json";
      const path = await save({
        defaultPath: defaultName,
        filters: [{ name: "Claudette JSON", extensions: ["json"] }],
      });
      if (!path) return;
      await writeBundleFile(path, json);
      setStatus(t("bundle_export_saved", "Saved export to {{path}}", { path }));
    } catch (err) {
      setError(factoryErrorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  const handleCopyJson = async () => {
    setBusy(true);
    setError(null);
    setStatus(null);
    try {
      const json = await buildJson();
      setPreviewJson(json);
      await clipboardWriteText(json).catch(() =>
        navigator.clipboard?.writeText(json).catch(() => {}),
      );
      setStatus(t("bundle_export_copied", "Copied bundle JSON to clipboard."));
    } catch (err) {
      setError(factoryErrorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  const handlePreview = async () => {
    setBusy(true);
    setError(null);
    try {
      setPreviewJson(await buildJson());
    } catch (err) {
      setError(factoryErrorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  const sourceBadges = (item: ListedBot | ListedWorkflow) => (
    <div className={styles.badges}>
      <span className={styles.badge}>{item.source}</span>
      {item.shadowed_by && (
        <span className={`${styles.badge} ${styles.badgeWarn}`}>
          {t("workflows_shadowed_by", { source: item.shadowed_by })}
        </span>
      )}
    </div>
  );
  // Which row this is depends on every row, so unusable ones are dropped after.
  const botItems = bots
    .map((listed) => ({ listed, key: rowKey(botRow(bots, listed)) }))
    .filter(({ listed }) => listed.bot !== null);
  const workflowItems = workflows
    .map((listed) => ({ listed, key: rowKey(workflowRow(workflows, listed)) }))
    .filter(({ listed }) => listed.definition !== null);

  return (
    <Modal title={t("bundle_export_title", "Export bots, workflows & factories")} onClose={onClose} wide>
      <div className={styles.body} data-testid="bundle-export-modal">
        <p className={styles.hint}>
          {t(
            "bundle_export_hint",
            "Choose one or more items to export into a portable Claudette JSON bundle. Machine-local IDs, spend, and run history are omitted.",
          )}
        </p>

        {loading && <LoadingLabel />}

        {!loading && (
          <>
            {initialSelection?.inline_recipe && (
              <div className={styles.group}>
                <h3 className={styles.groupTitle}>
                  {t("bundle_group_current_recipe", "Current factory recipe")}
                </h3>
                <ul className={styles.checkList}>
                  <li className={styles.checkItem}>
                    <label className={styles.checkLabel}>
                      <input
                        type="checkbox"
                        checked={includeInline}
                        onChange={(e) => setIncludeInline(e.target.checked)}
                      />
                      <span>{initialSelection.inline_recipe.name}</span>
                    </label>
                    {initialSelection.inline_recipe.recipe.workflow_lua && (
                      <span className={styles.badge}>Lua policy</span>
                    )}
                  </li>
                </ul>
              </div>
            )}

            {botItems.length > 0 && (
              <div className={styles.group}>
                <h3 className={styles.groupTitle}>{t("bundle_group_bots", "Bots")}</h3>
                <ul className={styles.checkList}>
                  {botItems.map(({ listed: b, key }) => (
                    <li key={key} className={styles.checkItem}>
                      <label className={styles.checkLabel}>
                        <input
                          type="checkbox"
                          checked={selectedBots.has(key)}
                          onChange={() => toggle(setSelectedBots, key)}
                        />
                        <span>{b.bot?.name || b.handle}</span>
                        <span className={styles.mono}>@{b.handle}</span>
                      </label>
                      {sourceBadges(b)}
                    </li>
                  ))}
                </ul>
              </div>
            )}

            {workflowItems.length > 0 && (
              <div className={styles.group}>
                <h3 className={styles.groupTitle}>{t("bundle_group_workflows", "Workflows")}</h3>
                <ul className={styles.checkList}>
                  {workflowItems.map(({ listed: w, key }) => (
                    <li key={key} className={styles.checkItem}>
                      <label className={styles.checkLabel}>
                        <input
                          type="checkbox"
                          checked={selectedWorkflows.has(key)}
                          onChange={() => toggle(setSelectedWorkflows, key)}
                        />
                        <span className={styles.mono}>{w.id}</span>
                        {w.origin_path && <span className={styles.hint}>{w.origin_path}</span>}
                      </label>
                      {sourceBadges(w)}
                    </li>
                  ))}
                </ul>
              </div>
            )}

            {templates.length > 0 && (
              <div className={styles.group}>
                <h3 className={styles.groupTitle}>
                  {t("bundle_group_templates", "Factory recipe templates")}
                </h3>
                <ul className={styles.checkList}>
                  {templates.map((tpl) => (
                    <li key={tpl.name} className={styles.checkItem}>
                      <label className={styles.checkLabel}>
                        <input
                          type="checkbox"
                          checked={selectedTemplates.has(tpl.name)}
                          onChange={() => toggle(setSelectedTemplates, tpl.name)}
                        />
                        <span>{tpl.name}</span>
                      </label>
                      <div className={styles.badges}>
                        <span className={styles.badge}>{tpl.recipe.roles.length} roles</span>
                        {tpl.recipe.workflow_lua && (
                          <span className={styles.badge}>Lua policy</span>
                        )}
                      </div>
                    </li>
                  ))}
                </ul>
              </div>
            )}

            {factories.length > 0 && (
              <div className={styles.group}>
                <h3 className={styles.groupTitle}>
                  {t("bundle_group_factories", "Factory blueprints")}
                </h3>
                <ul className={styles.checkList}>
                  {factories.map((f) => (
                    <li key={f.id} className={styles.checkItem}>
                      <label className={styles.checkLabel}>
                        <input
                          type="checkbox"
                          checked={selectedFactories.has(f.id)}
                          onChange={() => toggle(setSelectedFactories, f.id)}
                        />
                        <span>{f.name}</span>
                      </label>
                      <div className={styles.badges}>
                        <span className={styles.badge}>{f.status}</span>
                        {f.recipe.workflow_lua && <span className={styles.badge}>Lua policy</span>}
                      </div>
                    </li>
                  ))}
                </ul>
              </div>
            )}
          </>
        )}

        {error && (
          <p className={styles.error} role="alert">
            {error}
          </p>
        )}
        {status && (
          <p className={styles.statusOk} role="status">
            {status}
          </p>
        )}

        {previewJson && <pre className={styles.codePre}>{previewJson}</pre>}

        <div className={styles.actions}>
          <Button
            size="sm"
            variant="primary"
            disabled={busy || totalSelected === 0}
            data-field="bundle-export.save"
            onClick={() => void handleSaveFile()}
          >
            <Icon name="save" size={14} />
            <span>
              {t("bundle_save_file", "Save to file ({{count}})", { count: totalSelected })}
            </span>
          </Button>
          <Button
            size="sm"
            disabled={busy || totalSelected === 0}
            data-field="bundle-export.copy"
            onClick={() => void handleCopyJson()}
          >
            <Icon name="copy" size={14} />
            <span>{t("bundle_copy_json", "Copy JSON")}</span>
          </Button>
          <Button
            size="sm"
            variant="ghost"
            disabled={busy || totalSelected === 0}
            onClick={() => void handlePreview()}
          >
            <Icon name="code" size={14} />
            <span>{t("bundle_preview_json", "Preview JSON")}</span>
          </Button>
          <Button size="sm" variant="ghost" onClick={onClose}>
            {t("common:close", "Close")}
          </Button>
        </div>
      </div>
    </Modal>
  );
}
