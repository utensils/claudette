import { useCallback, useEffect, useId, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { writeText as clipboardWriteText } from "@tauri-apps/plugin-clipboard-manager";
import { deleteWorkflowDefinition, listWorkflowDefinitions } from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import type { ExportSelection } from "../../../types/bundle";
import type {
  ListedWorkflow,
  WorkflowList,
  WorkflowSource,
} from "../../../types/workflowDefinitions";
import { factoryErrorCode, factoryErrorMessage } from "../../../utils/factoryError";
import { Button, Icon, LoadingLabel, Surface } from "../../ui";
import { BundleExportModal } from "../bundle/BundleExportModal";
import { workflowRow } from "../bundle/exportRows";
import { BundleImportModal } from "../bundle/BundleImportModal";
import settings from "../Settings.module.css";
import { WorkflowDetailsDialog } from "../workflows/WorkflowDetailsDialog";
import { WorkflowEditor, editingOf, type WorkflowEditing } from "../workflows/WorkflowEditor";
import { cloneWorkflow, starterWorkflow, uniqueWorkflowId } from "../workflows/workflowModel";
import styles from "../workflows/Workflows.module.css";

interface Loaded {
  repositoryId: string | null;
  list: WorkflowList;
}

export function WorkflowsSettings() {
  const { t } = useTranslation("settings");
  const id = useId();
  const allRepositories = useAppStore((s) => s.repositories);
  const repositories = useMemo(
    () => allRepositories.filter((r) => !r.remote_connection_id),
    [allRepositories],
  );
  const activeRepositoryId = useAppStore(
    (s) => s.workspaces.find((w) => w.id === s.selectedWorkspaceId)?.repository_id ?? null,
  );
  const [picked, setPicked] = useState<string | null>(null);
  const repository =
    repositories.find((r) => r.id === (picked ?? activeRepositoryId)) ?? repositories[0] ?? null;
  const repositoryId = repository?.id ?? null;

  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [status, setStatus] = useState("");
  const [editing, setEditing] = useState<WorkflowEditing | null>(null);
  const [details, setDetails] = useState<ListedWorkflow | null>(null);
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);
  const [luaExpanded, setLuaExpanded] = useState(false);
  const [exportInitial, setExportInitial] = useState<ExportSelection | null>(null);
  const [importOpen, setImportOpen] = useState(false);

  const load = useCallback(async () => {
    try {
      const list = await listWorkflowDefinitions(repositoryId);
      setLoaded({ repositoryId, list });
      setError(null);
    } catch (err) {
      setError(factoryErrorMessage(err));
    }
  }, [repositoryId]);

  useEffect(() => {
    void load();
  }, [load]);

  const current = loaded?.repositoryId === repositoryId ? loaded.list : null;
  const workflows = current?.workflows ?? [];
  const allIds = workflows.map((w) => w.id);
  const bySource = (source: WorkflowSource) => workflows.filter((w) => w.source === source);

  const startDuplicate = (listed: ListedWorkflow) => {
    if (!listed.definition) return;
    const copy = cloneWorkflow(listed.definition);
    copy.id = uniqueWorkflowId(listed.id, allIds);
    setDetails(null);
    setStatus("");
    setEditing({ originalId: null, revision: null, definition: copy });
  };

  const handleDelete = async ({ id: wfId, revision }: ListedWorkflow) => {
    setError(null);
    setStatus("");
    try {
      await deleteWorkflowDefinition(wfId, revision ?? null);
      setConfirmDelete(null);
      await load();
      setStatus(t("workflows_deleted", "Deleted workflow {{id}}", { id: wfId }));
    } catch (err) {
      if (factoryErrorCode(err) === "workflow_changed") {
        // Show the version that is stored, so deleting it is a choice.
        setConfirmDelete(null);
        await load();
        setError(t("workflows_delete_changed", { id: wfId }));
      } else {
        setError(factoryErrorMessage(err));
      }
    }
  };

  if (editing) {
    return (
      <WorkflowEditor
        editing={editing}
        onSaved={(savedId) => {
          setEditing(null);
          setStatus(t("workflows_saved", "Saved workflow {{id}}", { id: savedId }));
          void load();
        }}
        onCancel={() => setEditing(null)}
      />
    );
  }

  const renderRow = (w: ListedWorkflow) => {
    const stepCount = w.definition ? Object.keys(w.definition.steps).length : 0;
    return (
      <li
        key={`${w.source}:${w.id}:${w.origin_path ?? ""}`}
        className={styles.row}
        data-workflow={`${w.source}:${w.id}`}
      >
        <div className={styles.rowMain}>
          <div className={styles.rowTitleLine}>
            <span className={styles.rowId}>{w.id || t("workflows_untitled", "Workflow")}</span>
            {w.definition && (
              <span className={styles.badge}>
                {t("workflows_step_count", "{{count}} steps", { count: stepCount })}
              </span>
            )}
            {w.shadowed_by && (
              <span className={`${styles.badge} ${styles.badgeWarn}`}>
                {t("workflows_shadowed_by", "Overridden by {{source}}", {
                  source: w.shadowed_by,
                })}
              </span>
            )}
            {w.issues.length > 0 && (
              <span className={`${styles.badge} ${styles.badgeErr}`}>
                {t("workflows_issue_count", "{{count}} issues", { count: w.issues.length })}
              </span>
            )}
          </div>
          <div className={styles.rowMeta}>
            {w.definition && (
              <span>{t("workflows_start_badge", "start: {{step}}", { step: w.definition.start })}</span>
            )}
            {w.origin_path && <span>{w.origin_path}</span>}
          </div>
        </div>

        <div className={styles.rowActions}>
          <Button size="sm" variant="ghost" data-field="view" onClick={() => setDetails(w)}>
            {t("workflows_view", "View")}
          </Button>
          {w.source === "app" && w.definition && (
            <Button
              size="sm"
              variant="ghost"
              data-field="edit"
              onClick={() => {
                setStatus("");
                setEditing(editingOf(w, w.definition!));
              }}
            >
              {t("workflows_edit", "Edit")}
            </Button>
          )}
          {w.definition && (
            <Button
              size="sm"
              variant="ghost"
              data-field="duplicate"
              onClick={() => startDuplicate(w)}
            >
              {t("workflows_duplicate", "Duplicate")}
            </Button>
          )}
          {w.definition && (
            <Button
              size="sm"
              variant="ghost"
              data-field="export"
              onClick={() =>
                setExportInitial({
                  workflows: [workflowRow(workflows, w)],
                  repository_id: repositoryId,
                })
              }
            >
              {t("workflows_export", "Export")}
            </Button>
          )}
          {w.source === "app" &&
            (confirmDelete === w.id ? (
              <>
                <Button
                  size="sm"
                  variant="destructive"
                  data-field="delete-confirm"
                  onClick={() => void handleDelete(w)}
                >
                  {t("workflows_delete_confirm", "Confirm delete")}
                </Button>
                <Button size="sm" variant="ghost" onClick={() => setConfirmDelete(null)}>
                  {t("common:cancel", "Cancel")}
                </Button>
              </>
            ) : (
              <Button
                size="sm"
                variant="ghost"
                data-field="delete"
                onClick={() => setConfirmDelete(w.id)}
              >
                {t("workflows_delete", "Delete")}
              </Button>
            ))}
        </div>
      </li>
    );
  };

  const renderGroup = (source: WorkflowSource, empty: string) => {
    const rows = bySource(source);
    if (rows.length === 0) return <p className={styles.hint}>{empty}</p>;
    return (
      <Surface as="ul" className={styles.list}>
        {rows.map(renderRow)}
      </Surface>
    );
  };

  return (
    <div className={styles.page} data-testid="workflows-settings">
      <header className={styles.headerRow}>
        <div>
          <h2 className={settings.sectionTitle}>{t("workflows_title", "Workflows")}</h2>
          <p className={settings.sectionDescription}>
            {t(
              "workflows_description",
              "View, edit, and share multi-step workflows and inspect repository Lua workflow policies. You can also ask Claudette Chat to author or update workflows.",
            )}
          </p>
        </div>
        <div className={styles.headerActions}>
          <Button
            size="sm"
            variant="ghost"
            data-field="workflows.chat"
            onClick={() => useAppStore.getState().openClaudetteChatDrawer()}
          >
            <Icon name="workflow" size={14} />
            <span>{t("workflows_design_in_chat", "Design in Claudette Chat")}</span>
          </Button>
          <Button
            size="sm"
            data-field="workflows.import"
            onClick={() => setImportOpen(true)}
          >
            {t("bundle_import", "Import")}
          </Button>
          <Button
            size="sm"
            data-field="workflows.export"
            onClick={() =>
              setExportInitial({
                workflows: bySource("app")
                  .filter((w) => w.definition)
                  .map((w) => workflowRow(workflows, w)),
                repository_id: repositoryId,
              })
            }
          >
            {t("bundle_export", "Export")}
          </Button>
        </div>
      </header>

      <p role="status" className={styles.status}>
        {status}
      </p>

      {error && (
        <div className={styles.foot}>
          <span role="alert" className={styles.fieldError}>
            {error}
          </span>
          <Button size="sm" onClick={() => void load()}>
            {t("workflows_reload", "Reload")}
          </Button>
        </div>
      )}

      {!current && !error && <LoadingLabel />}

      {current && (
        <>
          <section className={styles.group} aria-labelledby={`${id}-app`}>
            <div className={styles.groupHead}>
              <h3 id={`${id}-app`} className={styles.groupTitle}>
                {t("workflows_group_app", "Your workflows")}
              </h3>
              <Button
                size="sm"
                variant="primary"
                data-field="new"
                onClick={() => {
                  setStatus("");
                  setEditing({
                    originalId: null,
                    revision: null,
                    definition: starterWorkflow(allIds),
                  });
                }}
              >
                {t("workflows_new", "New workflow")}
              </Button>
            </div>
            {renderGroup(
              "app",
              t(
                "workflows_none_app",
                "No custom workflows yet. Create one here, duplicate a built-in workflow, or ask Claudette Chat to design one.",
              ),
            )}
          </section>

          <section className={styles.group} aria-labelledby={`${id}-builtin`}>
            <h3 id={`${id}-builtin`} className={styles.groupTitle}>
              {t("workflows_group_builtin", "Built-in workflows")}
            </h3>
            <p className={styles.hint}>
              {t(
                "workflows_group_builtin_hint",
                "Read-only starter workflows shipped with Claudette. Duplicate one to customize it.",
              )}
            </p>
            {renderGroup("builtin", "")}
          </section>
        </>
      )}

      {repository && (
        <section className={styles.group} aria-labelledby={`${id}-repo`}>
          <h3 id={`${id}-repo`} className={styles.groupTitle}>
            {t("workflows_group_repository", "Repository workflows")}
          </h3>
          <p className={styles.hint}>
            {t(
              "workflows_group_repository_hint",
              "Workflow definitions in .claudette/workflows/*.json and Lua factory workflow policies in .claudette/workflow.lua or .claudette.json.",
            )}
          </p>
          <div className={styles.toolbar}>
            <label className={styles.label} htmlFor={`${id}-repo-pick`}>
              {t("workflows_repository", "Repository")}
            </label>
            <select
              id={`${id}-repo-pick`}
              className={styles.repoSelect}
              data-field="repository"
              value={repository.id}
              onChange={(e) => {
                setStatus("");
                setError(null);
                setPicked(e.target.value);
              }}
            >
              {repositories.map((r) => (
                <option key={r.id} value={r.id}>
                  {r.name}
                </option>
              ))}
            </select>
            <Button size="sm" onClick={() => void load()}>
              {t("workflows_reload", "Reload")}
            </Button>
          </div>

          {current?.repository_problem ? (
            <p role="alert" className={styles.fieldError}>
              {current.repository_problem}
            </p>
          ) : (
            current &&
            renderGroup(
              "repository",
              t(
                "workflows_none_repository",
                "No .claudette/workflows/*.json files found in this repository.",
              ),
            )
          )}

          {current?.repository_lua_workflow && (
            <Surface className={styles.luaCard} data-testid="repo-lua-workflow-card">
              <div className={styles.stepHead}>
                <div className={styles.rowTitleLine}>
                  <Icon name="code" size={14} />
                  <span className={styles.rowId}>{current.repository_lua_workflow.origin}</span>
                  {current.repository_lua_workflow.summary?.hooks.map((hook) => (
                    <span key={hook} className={styles.badge}>
                      {hook}
                    </span>
                  ))}
                  {current.repository_lua_workflow.error && (
                    <span className={`${styles.badge} ${styles.badgeErr}`}>
                      {t("workflows_lua_invalid", "Invalid")}
                    </span>
                  )}
                </div>
                {current.repository_lua_workflow.source && (
                  <div className={styles.rowActions}>
                    <Button
                      size="sm"
                      variant="ghost"
                      onClick={() => setLuaExpanded((v) => !v)}
                    >
                      {luaExpanded
                        ? t("workflows_hide_source", "Hide source")
                        : t("workflows_view_source", "View source")}
                    </Button>
                    <Button
                      size="sm"
                      variant="ghost"
                      onClick={() => {
                        const src = current.repository_lua_workflow?.source ?? "";
                        void clipboardWriteText(src).catch(() =>
                          navigator.clipboard?.writeText(src).catch(() => {}),
                        );
                        setStatus(t("workflows_copied", "Copied"));
                      }}
                    >
                      <Icon name="copy" size={14} />
                      <span>{t("workflows_copy_source", "Copy")}</span>
                    </Button>
                  </div>
                )}
              </div>
              {current.repository_lua_workflow.error && (
                <p role="alert" className={styles.fieldError}>
                  {current.repository_lua_workflow.error}
                </p>
              )}
              {luaExpanded && current.repository_lua_workflow.source && (
                <pre className={styles.codePre}>{current.repository_lua_workflow.source}</pre>
              )}
            </Surface>
          )}
        </section>
      )}

      {details && (
        <WorkflowDetailsDialog
          listed={details}
          onClose={() => setDetails(null)}
          onEdit={
            details.source === "app" && details.definition
              ? () => {
                  setDetails(null);
                  setEditing(editingOf(details, details.definition!));
                }
              : undefined
          }
          onDuplicate={details.definition ? () => startDuplicate(details) : undefined}
          onExport={
            details.definition
              ? () => {
                  setDetails(null);
                  setExportInitial({
                    workflows: [workflowRow(workflows, details)],
                    repository_id: repositoryId,
                  });
                }
              : undefined
          }
        />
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
          onImported={() => {
            void load();
            setStatus(t("bundle_import_done", "Imported items updated."));
          }}
        />
      )}
    </div>
  );
}
