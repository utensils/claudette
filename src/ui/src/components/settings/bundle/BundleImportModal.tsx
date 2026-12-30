import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { open } from "@tauri-apps/plugin-dialog";
import {
  applyClaudetteBundleImport,
  previewClaudetteBundleImport,
  readBundleFile,
} from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import type {
  BundleImportPreview,
  BundleImportResult,
  ConflictResolution,
  FactoryBlueprint,
} from "../../../types/bundle";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { Modal } from "../../modals/Modal";
import { Button, Icon, SegmentedControl } from "../../ui";
import { blueprintSetupData } from "./blueprintSetup";
import {
  BotContents,
  ConflictBadges,
  FullContents,
  WorkflowCommands,
  hidesOthers,
} from "./BundlePreviewParts";
import {
  DefaultRecipeChoice,
  defaultRecipeCandidate,
  type DefaultRecipeAnswer,
} from "./DefaultRecipeChoice";
import styles from "./BundleModals.module.css";

interface BundleImportModalProps {
  onClose: () => void;
  onImported?: (result: BundleImportResult) => void;
}

export function BundleImportModal({ onClose, onImported }: BundleImportModalProps) {
  const { t } = useTranslation("settings");
  const [rawJson, setRawJson] = useState("");
  const [conflictResolution, setConflictResolution] = useState<ConflictResolution>("rename");
  const [defaultAnswer, setDefaultAnswer] = useState<DefaultRecipeAnswer | null>(null);
  const [previewed, setPreviewed] = useState<{ text: string; preview: BundleImportPreview } | null>(
    null,
  );
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [importing, setImporting] = useState(false);
  const [result, setResult] = useState<BundleImportResult | null>(null);
  const [importError, setImportError] = useState<string | null>(null);

  // Choices are about one bundle, and the answer also about one conflict policy.
  useEffect(() => setConflictResolution("rename"), [rawJson]);
  useEffect(() => setDefaultAnswer(null), [rawJson, conflictResolution]);

  const preview = previewed?.preview ?? null;
  /** Whether the preview on screen is of the text in the box. */
  const upToDate = previewed?.text === rawJson.trim();

  useEffect(() => {
    const trimmed = rawJson.trim();
    if (!trimmed) {
      setPreviewed(null);
      setPreviewError(null);
      return;
    }
    let cancelled = false;
    const timer = window.setTimeout(() => {
      previewClaudetteBundleImport(trimmed)
        .then((res) => {
          if (!cancelled) {
            setPreviewed({ text: trimmed, preview: res });
            setPreviewError(null);
          }
        })
        .catch((err) => {
          if (!cancelled) {
            setPreviewed(null);
            setPreviewError(factoryErrorMessage(err));
          }
        });
    }, 200);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [rawJson]);

  const handleOpenFile = async () => {
    setImportError(null);
    setResult(null);
    try {
      const selected = await open({
        multiple: false,
        filters: [{ name: "Claudette JSON", extensions: ["json"] }],
      });
      if (!selected || typeof selected !== "string") return;
      const text = await readBundleFile(selected);
      setRawJson(text);
    } catch (err) {
      setPreviewError(factoryErrorMessage(err));
    }
  };

  const handleImport = async () => {
    if (!previewed || !upToDate || importing) return;
    setImporting(true);
    setImportError(null);
    try {
      const res = await applyClaudetteBundleImport(previewed.text, {
        conflict_resolution: conflictResolution,
        change_default_recipe: defaultAnswer === "change",
      });
      setResult(res);
      onImported?.(res);
    } catch (err) {
      setImportError(factoryErrorMessage(err));
    } finally {
      setImporting(false);
    }
  };

  const openBlueprintInSetup = (bp: FactoryBlueprint) => {
    const store = useAppStore.getState();
    onClose();
    store.closeSettings();
    store.openModal("createFactory", { ...blueprintSetupData(bp) });
  };

  const hasConflicts = Boolean(
    preview &&
      (preview.bots.some((b) => b.conflict) ||
        preview.workflows.some((w) => w.conflict) ||
        preview.recipe_templates.some((r) => r.conflict)),
  );
  const hidesAny = [...(preview?.bots ?? []), ...(preview?.workflows ?? [])].some((item) =>
    hidesOthers(item.conflict_with),
  );

  const defaultCandidate = defaultRecipeCandidate(
    preview?.recipe_templates ?? [],
    conflictResolution,
  );

  return (
    <Modal title={t("bundle_import_title", "Import bots, workflows & factories")} onClose={onClose} wide>
      <div className={styles.body} data-testid="bundle-import-modal">
        <p className={styles.hint}>
          {t(
            "bundle_import_hint",
            "Open a Claudette bundle (.json) or paste JSON for a bundle, single bot, workflow, recipe template, or factory blueprint. Factory blueprints open in Factory Setup for review and never start automatically.",
          )}
        </p>

        <div className={styles.actions}>
          <Button size="sm" data-field="bundle-import.open-file" onClick={() => void handleOpenFile()}>
            <Icon name="folder-open" size={14} />
            <span>{t("bundle_open_file", "Open JSON file…")}</span>
          </Button>
          {rawJson && (
            <Button
              size="sm"
              variant="ghost"
              onClick={() => {
                setRawJson("");
                setPreviewed(null);
                setPreviewError(null);
                setResult(null);
                setImportError(null);
              }}
            >
              {t("bundle_clear", "Clear")}
            </Button>
          )}
        </div>

        <textarea
          className={styles.codeArea}
          data-field="bundle-import.json"
          rows={7}
          spellCheck={false}
          placeholder={t(
            "bundle_paste_placeholder",
            "Paste exported Claudette bundle JSON here…",
          )}
          value={rawJson}
          onChange={(e) => {
            setResult(null);
            setImportError(null);
            setRawJson(e.target.value);
          }}
        />

        {previewError && (
          <p className={styles.error} role="alert" data-field="bundle-import.error">
            {previewError}
          </p>
        )}

        {preview && (
          <div className={styles.group} data-testid="bundle-import-preview">
            <div className={styles.groupHead}>
              <h3 className={styles.groupTitle}>
                {t("bundle_preview_heading", "Ready to import ({{count}} items)", {
                  count: preview.total_items,
                })}
              </h3>
              {hasConflicts && (
                <SegmentedControl<ConflictResolution>
                  aria-label={t("bundle_conflict_policy", "When an item already exists")}
                  value={conflictResolution}
                  onChange={setConflictResolution}
                  options={[
                    { value: "rename", label: t("bundle_conflict_rename", "Rename") },
                    { value: "skip", label: t("bundle_conflict_skip", "Skip") },
                    { value: "overwrite", label: t("bundle_conflict_overwrite", "Overwrite") },
                  ]}
                />
              )}
            </div>

            {hidesAny && conflictResolution === "overwrite" && (
              <p className={styles.hint} role="status">
                {t("bundle_conflict_hides_hint")}
              </p>
            )}

            {preview.bots.map((bot) => (
              <div key={`bot:${bot.handle}`} className={styles.previewItem}>
                <div className={styles.previewRow}>
                  <div>
                    <strong>{bot.name || bot.handle}</strong>{" "}
                    <span className={styles.mono}>@{bot.handle}</span>
                  </div>
                  <div className={styles.badges}>
                    <span className={styles.badge}>bot</span>
                    <span
                      className={`${styles.badge} ${bot.elevated_permission ? styles.badgeWarn : ""}`}
                    >
                      {bot.permission}
                    </span>
                    {bot.elevated_permission && (
                      <span className={`${styles.badge} ${styles.badgeWarn}`}>
                        {t("bundle_elevated_access", "Edits files")}
                      </span>
                    )}
                    <ConflictBadges holders={bot.conflict_with} />
                  </div>
                </div>
                <BotContents bot={bot.bot} />
                <FullContents value={bot.bot} />
                {bot.issues.map((msg, i) => (
                  <p key={i} className={styles.error}>
                    {msg}
                  </p>
                ))}
              </div>
            ))}

            {preview.workflows.map((wf) => (
              <div key={`wf:${wf.id}`} className={styles.previewItem}>
                <div className={styles.previewRow}>
                  <span className={styles.mono}>{wf.id}</span>
                  <div className={styles.badges}>
                    <span className={styles.badge}>workflow</span>
                    <span className={styles.badge}>{wf.step_count} steps</span>
                    <ConflictBadges holders={wf.conflict_with} />
                  </div>
                </div>
                <WorkflowCommands definition={wf.definition} />
                <FullContents value={wf.definition} />
                {wf.issues.map((msg, i) => (
                  <p key={i} className={styles.error}>
                    {msg}
                  </p>
                ))}
              </div>
            ))}

            {preview.recipe_templates.map((tpl) => (
              <div key={`tpl:${tpl.name}`} className={styles.previewItem}>
                <div className={styles.previewRow}>
                  <strong>{tpl.name}</strong>
                  <div className={styles.badges}>
                    <span className={styles.badge}>recipe template</span>
                    <span className={styles.badge}>{tpl.role_count} roles</span>
                    {tpl.has_workflow_lua && <span className={styles.badge}>Lua policy</span>}
                    {tpl.conflict && (
                      <span className={`${styles.badge} ${styles.badgeWarn}`}>
                        {t("bundle_conflict_badge", "Exists")}
                      </span>
                    )}
                  </div>
                </div>
                <FullContents value={tpl.template} />
                {tpl.issues.map((msg, i) => (
                  <p key={i} className={styles.error}>
                    {msg}
                  </p>
                ))}
              </div>
            ))}

            {defaultCandidate && !result && (
              <DefaultRecipeChoice
                template={defaultCandidate}
                answer={defaultAnswer}
                onAnswer={setDefaultAnswer}
              />
            )}

            {preview.factories.map((bp, idx) => (
              <div key={`bp:${bp.name}:${idx}`} className={styles.previewItem}>
                <div className={styles.previewRow}>
                  <div>
                    <strong>{bp.name || t("bundle_untitled_factory", "Factory blueprint")}</strong>
                    {bp.goal && <p className={styles.hint}>{bp.goal}</p>}
                  </div>
                  <div className={styles.badges}>
                    <span className={styles.badge}>factory blueprint</span>
                    <span className={styles.badge}>{bp.task_count} tasks</span>
                    {bp.has_workflow_lua && <span className={styles.badge}>Lua policy</span>}
                    {bp.elevated_permissions.length > 0 && (
                      <span className={`${styles.badge} ${styles.badgeWarn}`}>
                        {bp.elevated_permissions.join(", ")}
                      </span>
                    )}
                  </div>
                </div>
                <FullContents value={bp.blueprint} />
                {bp.issues.map((msg, i) => (
                  <p key={i} className={styles.error}>
                    {msg}
                  </p>
                ))}
              </div>
            ))}
          </div>
        )}

        {importError && (
          <p className={styles.error} role="alert">
            {importError}
          </p>
        )}

        {result && (
          <div className={styles.group} data-testid="bundle-import-result">
            <p className={styles.statusOk} role="status">
              {t(
                "bundle_import_summary",
                "Imported {{bots}} bot(s), {{workflows}} workflow(s), {{templates}} recipe template(s).",
                {
                  bots: result.imported_bots.length,
                  workflows: result.imported_workflows.length,
                  templates: result.imported_recipe_templates.length,
                },
              )}
            </p>
            {result.warnings.map((w, i) => (
              <p key={i} className={styles.error}>
                {w}
              </p>
            ))}
            {result.factory_blueprints.map((bp, idx) => (
              <div key={`launch:${bp.name}:${idx}`} className={styles.previewItem}>
                <div className={styles.previewRow}>
                  <div>
                    <strong>{bp.name || t("bundle_untitled_factory", "Factory blueprint")}</strong>
                    <p className={styles.hint}>
                      {t(
                        "bundle_blueprint_ready",
                        "Open in Factory Setup to pick a repository, review permissions, and create as draft or start.",
                      )}
                    </p>
                  </div>
                  <Button
                    size="sm"
                    variant="primary"
                    data-field="bundle-import.open-blueprint"
                    onClick={() => openBlueprintInSetup(bp)}
                  >
                    {t("bundle_open_factory_setup", "Open in Factory Setup")}
                  </Button>
                </div>
              </div>
            ))}
          </div>
        )}

        <div className={styles.actions}>
          {!result && (
            <Button
              size="sm"
              variant="primary"
              disabled={!upToDate || importing || Boolean(defaultCandidate && !defaultAnswer)}
              data-field="bundle-import.apply"
              onClick={() => void handleImport()}
            >
              {importing
                ? t("bundle_importing", "Importing…")
                : t("bundle_import_confirm", "Import")}
            </Button>
          )}
          <Button size="sm" variant="ghost" onClick={onClose}>
            {t("common:close", "Close")}
          </Button>
        </div>
      </div>
    </Modal>
  );
}
