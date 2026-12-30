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
  DefaultRecipeChoice,
  FactoryBlueprint,
  ImportConflict,
  UnreadableItem,
  WorkflowCommandPreview,
  WorkflowImportPreview,
} from "../../../types/bundle";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { Modal } from "../../modals/Modal";
import { Button, Icon, SegmentedControl } from "../../ui";
import { promptParts } from "../bots/botModel";
import styles from "./BundleModals.module.css";

/** The badges of the readable items, so both groups name a kind alike. */
const KIND_BADGE = {
  bot: "bot",
  workflow: "workflow",
  recipe_template: "recipe template",
  factory: "factory blueprint",
} as const satisfies Record<UnreadableItem["kind"], string>;

interface BundleImportModalProps {
  onClose: () => void;
  onImported?: (result: BundleImportResult) => void;
}

interface PreviewState {
  rawJson: string;
  preview: BundleImportPreview;
}

function commandsOfWorkflow(wf: WorkflowImportPreview): WorkflowCommandPreview[] {
  if (wf.commands && wf.commands.length > 0) return wf.commands;
  const out: WorkflowCommandPreview[] = [];
  for (const [stepName, step] of Object.entries(wf.definition.steps ?? {})) {
    if (step.type === "command") {
      out.push({
        step: stepName,
        run: step.run,
        needs_approval: step.needs_approval !== false,
      });
    }
  }
  return out;
}

export function BundleImportModal({ onClose, onImported }: BundleImportModalProps) {
  const { t } = useTranslation("settings");
  const [rawJson, setRawJson] = useState("");
  const [conflictResolution, setConflictResolution] = useState<ConflictResolution>("rename");
  const [defaultRecipeChoice, setDefaultRecipeChoice] = useState<DefaultRecipeChoice | null>(null);
  const [previewState, setPreviewState] = useState<PreviewState | null>(null);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [importing, setImporting] = useState(false);
  const [result, setResult] = useState<BundleImportResult | null>(null);
  const [importError, setImportError] = useState<string | null>(null);

  const trimmed = rawJson.trim();
  const isPreviewCurrent = previewState !== null && previewState.rawJson === trimmed;
  const preview = isPreviewCurrent ? previewState.preview : null;

  useEffect(() => {
    if (!trimmed) {
      setPreviewState(null);
      setPreviewError(null);
      setDefaultRecipeChoice(null);
      return;
    }
    let cancelled = false;
    const timer = window.setTimeout(() => {
      previewClaudetteBundleImport(trimmed)
        .then((res) => {
          if (!cancelled) {
            setPreviewState({ rawJson: trimmed, preview: res });
            setPreviewError(null);
            setDefaultRecipeChoice(null);
          }
        })
        .catch((err) => {
          if (!cancelled) {
            setPreviewState(null);
            setPreviewError(factoryErrorMessage(err));
            setDefaultRecipeChoice(null);
          }
        });
    }, 200);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [trimmed]);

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

  const defaultImpact = preview?.default_recipe_impact ?? null;
  const needsDefaultChoice = Boolean(
    defaultImpact &&
      (defaultImpact.kind === "becomes_default" ||
        (defaultImpact.kind === "overwrites_default" && conflictResolution === "overwrite")),
  );

  const canImport =
    isPreviewCurrent &&
    preview !== null &&
    preview.total_items > 0 &&
    !importing &&
    (!needsDefaultChoice || defaultRecipeChoice !== null);

  const handleImport = async () => {
    if (!previewState || previewState.rawJson !== rawJson.trim() || importing) return;
    if (needsDefaultChoice && defaultRecipeChoice === null) return;
    setImporting(true);
    setImportError(null);
    try {
      const res = await applyClaudetteBundleImport(previewState.rawJson, {
        conflict_resolution: conflictResolution,
        default_recipe_choice: needsDefaultChoice ? defaultRecipeChoice : null,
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
    store.openModal("createFactory", {
      name: bp.name,
      goal: bp.goal,
      maxWorkers: bp.max_workers,
      budgetUsd: bp.budget_usd ?? null,
      deliveryMode: bp.delivery_mode,
      permissions: bp.permissions,
      recipe: bp.recipe,
      tasks: (bp.tasks ?? []).map((task) => ({
        title: task.title,
        spec: task.spec ?? "",
        risk: task.risk ?? "routine",
        hot_files: task.hot_files ?? [],
        acceptance: task.acceptance ?? [],
        out_of_scope: task.out_of_scope ?? "",
        depends_on: task.depends_on ?? [],
        implement_role: task.implement_role ?? null,
        review_role: task.review_role ?? null,
      })),
    });
  };

  const conflictLabel = (c: ImportConflict): string => {
    switch (c.kind) {
      case "app":
        return t("bundle_conflict_badge", "Exists");
      case "builtin":
        return t("bundle_conflict_builtin", "Replaces built-in");
      case "repository":
        return t("bundle_conflict_repository", "Replaces {{repo}} item", {
          repo: c.repository_name,
        });
    }
  };

  const renderConflictBadges = (conflicts: ImportConflict[] | undefined, fallback: boolean) => {
    if (conflicts && conflicts.length > 0) {
      return conflicts.map((c, idx) => (
        <span
          key={`${c.kind}:${c.kind === "repository" ? c.repository_name : idx}`}
          className={`${styles.badge} ${styles.badgeWarn}`}
        >
          {conflictLabel(c)}
        </span>
      ));
    }
    if (fallback) {
      return (
        <span className={`${styles.badge} ${styles.badgeWarn}`}>
          {t("bundle_conflict_badge", "Exists")}
        </span>
      );
    }
    return null;
  };

  const hasConflicts = Boolean(
    preview &&
      (preview.bots.some((b) => b.conflict) ||
        preview.workflows.some((w) => w.conflict) ||
        preview.recipe_templates.some((r) => r.conflict)),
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
                setPreviewState(null);
                setPreviewError(null);
                setDefaultRecipeChoice(null);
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

        {trimmed !== "" && !isPreviewCurrent && !previewError && (
          <p className={styles.hint} data-field="bundle-import.checking">
            {t("bundle_preview_updating", "Checking bundle…")}
          </p>
        )}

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
                  onChange={(next) => {
                    setConflictResolution(next);
                    setDefaultRecipeChoice(null);
                  }}
                  options={[
                    { value: "rename", label: t("bundle_conflict_rename", "Rename") },
                    { value: "skip", label: t("bundle_conflict_skip", "Skip") },
                    { value: "overwrite", label: t("bundle_conflict_overwrite", "Overwrite") },
                  ]}
                />
              )}
            </div>

            {preview.bots.map((bot) => {
              const parts = promptParts(bot.bot.instructions);
              return (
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
                        data-field="bundle-import.bot-permission"
                      >
                        {t(`bots_access_${bot.permission}`, bot.permission)}
                      </span>
                      {bot.elevated_permission && (
                        <span className={`${styles.badge} ${styles.badgeWarn}`}>
                          {t("bundle_elevated_access", "Edits files")}
                        </span>
                      )}
                      {renderConflictBadges(bot.conflicts, bot.conflict)}
                    </div>
                  </div>
                  {parts.length > 0 && (
                    <div className={styles.previewDetails} data-field="bundle-import.bot-instructions">
                      {parts.map(({ kind, text }) => (
                        <div key={kind} className={styles.detailBlock}>
                          <span className={styles.detailLabel}>
                            {t(`bots_part_${kind}`, kind)}
                          </span>
                          <pre className={styles.detailPre}>{text}</pre>
                        </div>
                      ))}
                    </div>
                  )}
                  {bot.issues.map((msg, i) => (
                    <p key={i} className={styles.error}>
                      {msg}
                    </p>
                  ))}
                </div>
              );
            })}

            {preview.workflows.map((wf) => {
              const commands = commandsOfWorkflow(wf);
              return (
                <div key={`wf:${wf.id}`} className={styles.previewItem}>
                  <div className={styles.previewRow}>
                    <span className={styles.mono}>{wf.id}</span>
                    <div className={styles.badges}>
                      <span className={styles.badge}>workflow</span>
                      <span className={styles.badge}>{wf.step_count} steps</span>
                      {renderConflictBadges(wf.conflicts, wf.conflict)}
                    </div>
                  </div>
                  {commands.length > 0 && (
                    <div className={styles.previewDetails} data-field="bundle-import.workflow-commands">
                      <span className={styles.detailLabel}>
                        {t("bundle_workflow_commands", "Commands this workflow runs")}
                      </span>
                      <ul className={styles.commandList}>
                        {commands.map((cmd) => (
                          <li key={cmd.step} className={styles.commandItem}>
                            <span className={styles.mono}>{cmd.step}:</span>{" "}
                            <code className={styles.commandCode}>{cmd.run.join(" ")}</code>
                            <span
                              className={`${styles.badge} ${!cmd.needs_approval ? styles.badgeWarn : ""}`}
                            >
                              {cmd.needs_approval
                                ? t("bundle_command_needs_approval", "Needs approval")
                                : t("bundle_command_no_approval", "Runs without approval")}
                            </span>
                          </li>
                        ))}
                      </ul>
                    </div>
                  )}
                  {wf.issues.map((msg, i) => (
                    <p key={i} className={styles.error}>
                      {msg}
                    </p>
                  ))}
                </div>
              );
            })}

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
                {tpl.issues.map((msg, i) => (
                  <p key={i} className={styles.error}>
                    {msg}
                  </p>
                ))}
              </div>
            ))}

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
                {bp.issues.map((msg, i) => (
                  <p key={i} className={styles.error}>
                    {msg}
                  </p>
                ))}
              </div>
            ))}

            {preview.unreadable.length > 0 && (
              <div className={styles.group} role="alert" data-testid="bundle-import-unreadable">
                <h3 className={styles.groupTitle}>
                  {t("bundle_unreadable_heading", "Can't be read and will be skipped ({{count}})", {
                    count: preview.unreadable.length,
                  })}
                </h3>
                {preview.unreadable.map((item) => (
                  <div key={`${item.kind}:${item.position}`} className={styles.previewItem}>
                    <div className={styles.previewRow}>
                      <span className={styles.mono}>
                        {item.name ??
                          t("bundle_unreadable_unnamed", "Item {{position}}, without a name", {
                            position: item.position,
                          })}
                      </span>
                      <span className={styles.badge}>{KIND_BADGE[item.kind]}</span>
                    </div>
                    {item.issues.map((msg, i) => (
                      <p key={i} className={styles.error}>
                        {msg}
                      </p>
                    ))}
                  </div>
                ))}
              </div>
            )}

            {needsDefaultChoice && defaultImpact && (
              <fieldset
                className={styles.defaultChoiceBox}
                data-testid="bundle-default-recipe-choice"
              >
                <legend className={styles.defaultChoiceLegend}>
                  {t("bundle_default_recipe_heading", "Default recipe for new factories")}
                </legend>
                <p className={styles.hint}>
                  {defaultImpact.kind === "becomes_default"
                    ? t(
                        "bundle_default_recipe_becomes_msg",
                        "New factories currently use the built-in default recipe. Importing \"{{name}}\" saves it first in your template list, making it the default for new factories unless a repository sets its own.",
                        { name: defaultImpact.template_name },
                      )
                    : t(
                        "bundle_default_recipe_overwrites_msg",
                        "\"{{name}}\" is your current default recipe for new factories. Overwriting it changes the default for new factories.",
                        { name: defaultImpact.template_name },
                      )}
                </p>
                <div className={styles.choiceList}>
                  <label className={styles.checkLabel}>
                    <input
                      type="radio"
                      name="bundle-default-recipe"
                      value="use_imported"
                      data-field="bundle-import.default-use-imported"
                      checked={defaultRecipeChoice === "use_imported"}
                      onChange={() => setDefaultRecipeChoice("use_imported")}
                    />
                    <span>
                      {defaultImpact.kind === "becomes_default"
                        ? t(
                            "bundle_default_recipe_use_imported",
                            "Make \"{{name}}\" the default for new factories",
                            { name: defaultImpact.template_name },
                          )
                        : t(
                            "bundle_default_recipe_overwrite_default",
                            "Overwrite \"{{name}}\" as the default",
                            { name: defaultImpact.template_name },
                          )}
                    </span>
                  </label>
                  <label className={styles.checkLabel}>
                    <input
                      type="radio"
                      name="bundle-default-recipe"
                      value="keep_current"
                      data-field="bundle-import.default-keep-current"
                      checked={defaultRecipeChoice === "keep_current"}
                      onChange={() => setDefaultRecipeChoice("keep_current")}
                    />
                    <span>
                      {defaultImpact.kind === "becomes_default"
                        ? t(
                            "bundle_default_recipe_keep_builtin",
                            "Keep the built-in default (skip recipe templates)",
                          )
                        : t(
                            "bundle_default_recipe_keep_copy",
                            "Keep \"{{name}}\" as default and import as a copy",
                            { name: defaultImpact.template_name },
                          )}
                    </span>
                  </label>
                </div>
              </fieldset>
            )}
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
              disabled={!canImport}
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
