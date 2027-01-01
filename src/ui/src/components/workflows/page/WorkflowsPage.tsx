import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import type { ExportSelection } from "../../../types/bundle";
import type { ListedWorkflow, WorkflowDefinition } from "../../../types/workflowDefinitions";
import { factoryErrorCode, factoryErrorMessage } from "../../../utils/factoryError";
import { currentRepositoryId } from "../../documents/library/decisionsModel";
import { BundleExportModal } from "../../settings/bundle/BundleExportModal";
import { BundleImportModal } from "../../settings/bundle/BundleImportModal";
import { starterWorkflow } from "../edit/create";
import { CommandApprovalState } from "./CommandApprovalState";
import { RunningNow } from "../run/RunningNow";
import { openStartForm } from "../start/openStartForm";
import { startable } from "../start/startModel";
import { WorkflowEditor, editingOf, type WorkflowEditing } from "../edit/WorkflowEditor";
import { PanelHeader } from "../../shared/PanelHeader";
import { Button, Icon, LoadingLabel } from "../../ui";
import { readableName } from "../../../utils/readableName";
import { revealHidden } from "../../../utils/revealInvisible";
import { rowsOf, titleOf, localized, rawDefinition } from "./pageModel";
import { useWorkflowData } from "./useWorkflowData";
import { WorkflowDetail } from "./WorkflowDetail";
import { WorkflowList } from "./WorkflowList";
import {
  deleteWorkflow,
  duplicateEditing,
  exportSelection,
  newEditing,
} from "./workflowActions";
import styles from "./Workflows.module.css";

const NEW_BUTTON = '[data-field="new"]';

/** The Workflows page: the list, one workflow, or the editor. */
export function WorkflowsPage() {
  const { t } = useTranslation("workflows");
  const allRepositories = useAppStore((s) => s.repositories);
  // A paired server's repositories are not on this machine.
  const repositories = useMemo(() => allRepositories.filter((r) => !r.remote_connection_id), [allRepositories]);
  const picked = useAppStore((s) => s.workflowsRepositoryId);
  const inView = useAppStore((s) =>
    currentRepositoryId(s.selectedWorkspaceId, s.selectedRepositoryId, s.workspaces),
  );
  const repository =
    repositories.find((r) => r.id === picked) ??
    repositories.find((r) => r.id === inView) ??
    repositories[0] ??
    null;
  const repositoryId = repository?.id ?? null;
  const selected = useAppStore((s) => s.workflowsSelected);
  const select = useAppStore((s) => s.selectWorkflow);

  const { list, bots, botsError, error, setError, reload } = useWorkflowData(repositoryId);
  const botView = useMemo(
    () => (bots ? { bots: bots.bots, partial: !!bots.repository_problem } : null),
    [bots],
  );
  const botsProblem = bots?.repository_problem ?? botsError;
  const rows = useMemo(() => rowsOf(list?.workflows ?? []), [list]);
  const open = rows.find((r) => r.key === selected);

  const [status, setStatus] = useState("");
  /** A save whose list has not been read back yet. */
  const [saving, setSaving] = useState(false);
  const [editing, setEditing] = useState<WorkflowEditing | null>(null);
  const [exportInitial, setExportInitial] = useState<ExportSelection | null>(null);
  const [importOpen, setImportOpen] = useState(false);
  /** What to put focus back on once the list shows again: a row, or New. */
  const returnTo = useRef<string | null>(null);
  const page = useRef<HTMLDivElement>(null);

  const setWorkflowsEditing = useAppStore((s) => s.setWorkflowsEditing);
  const isEditing = editing !== null;
  useEffect(() => {
    setWorkflowsEditing(isEditing);
    return () => setWorkflowsEditing(false);
  }, [isEditing, setWorkflowsEditing]);

  // Deleted or renamed somewhere else while its page was open.
  const gone = selected !== null && !!list && !open && !editing && !saving;
  useEffect(() => {
    if (!gone) return;
    returnTo.current = NEW_BUTTON;
    select(null);
    setStatus(t("gone"));
  }, [gone, select, t]);

  useEffect(() => {
    if (selected !== null || editing || !returnTo.current) return;
    const target = page.current?.querySelector<HTMLElement>(returnTo.current);
    if (!target) return;
    target.focus();
    returnTo.current = null;
  });

  const startEditing = (next: WorkflowEditing) => {
    setStatus("");
    setEditing(next);
  };
  /** A copy to edit, called after what the original is called on screen. */
  const copyOf = (listed: ListedWorkflow, definition: WorkflowDefinition) => {
    const shown = listed.definition ? localized(t, listed.source, listed.definition) : definition;
    return duplicateEditing(
      list?.workflows ?? [],
      listed,
      definition,
      shown.title || readableName(listed.id) || listed.id,
      (title, n) => (n === 1 ? t("copy_title", { title }) : t("copy_title_numbered", { title, number: n })),
    );
  };
  // Back from another view, such as after making a bot.
  const shown = useAppStore((s) => s.workflowsOpen);
  const wasShown = useRef(shown);
  useEffect(() => {
    if (shown && !wasShown.current && isEditing) void reload();
    wasShown.current = shown;
  }, [shown, isEditing, reload]);
  const exportRows = (chosen: ListedWorkflow[]) =>
    setExportInitial(exportSelection(list?.workflows ?? [], chosen, repositoryId));
  const openRow = (key: string) => {
    setStatus("");
    returnTo.current = `[data-open="${CSS.escape(key)}"]`;
    select(key);
  };
  const remove = async (listed: ListedWorkflow) => {
    setError(null);
    setStatus("");
    const name = revealHidden(titleOf(rawDefinition(listed), listed));
    try {
      await deleteWorkflow(listed);
    } catch (err) {
      if (factoryErrorCode(err) === "workflow_changed") {
        // Show the version that is stored, so deleting it is a choice.
        await reload();
        setError(t("delete_changed", { name }));
      } else {
        setError(factoryErrorMessage(err));
      }
      return;
    }
    returnTo.current = NEW_BUTTON;
    select(null);
    await reload();
    setStatus(t("deleted", { name }));
  };

  /** The start form for a workflow of this page, which makes its own chat. */
  const run = (listed: ListedWorkflow) =>
    openStartForm({ workflow: { source: listed.source, id: listed.id }, repositoryId });

  const mine = rows.filter((r) => r.listed.source === "app" && r.listed.definition).map((r) => r.listed);
  const actions = {
    onEdit: (listed: ListedWorkflow) => {
      if (listed.definition) startEditing(editingOf(listed, listed.definition));
    },
    onDuplicate: (listed: ListedWorkflow) => {
      if (listed.definition) startEditing(copyOf(listed, listed.definition));
    },
    onExport: (listed: ListedWorkflow) => exportRows([listed]),
    onDelete: (listed: ListedWorkflow) => void remove(listed),
  };

  const content = () => {
    if (editing) {
      return (
        <WorkflowEditor
          editing={editing}
          bots={botView}
          onSaved={(id) => {
            setEditing(null);
            setStatus(t("saved", { id }));
            // Its page, when it was opened from one: the id may be new.
            setSaving(true);
            if (selected !== null) select(`app:${id}:`);
            void reload().finally(() => setSaving(false));
          }}
          onCancel={() => {
            setEditing(null);
            // It may have been saved somewhere else while the editor was open.
            setSaving(true);
            void reload().finally(() => setSaving(false));
          }}
        />
      );
    }
    if (list && open) {
      return (
        <WorkflowDetail
          key={open.key}
          listed={open.listed}
          definition={
            open.listed.definition
              ? localized(t, open.listed.source, open.listed.definition)
              : rawDefinition(open.listed)
          }
          bots={botView}
          onRun={repository && startable(open.listed) ? () => run(open.listed) : undefined}
          approval={
            <CommandApprovalState
              key={open.listed.id}
              listed={open.listed}
              repositoryId={repositoryId}
              onWithdrawn={() => void reload()}
            />
          }
          onBack={() => select(null)}
          onSwapBot={(definition) =>
            startEditing(
              open.listed.source === "app"
                ? { ...editingOf(open.listed, definition), changed: true }
                : { ...copyOf(open.listed, definition), changed: true },
            )
          }
          {...actions}
        />
      );
    }
    return (
      <div className={styles.scroll}>
        <div className={styles.page}>
          <header className={styles.header}>
            <div className={styles.headerText}>
              <p className={styles.lead}>{t("intro")}</p>
            </div>
            <div className={styles.actions}>
              <Button
                size="sm"
                variant="ghost"
                data-field="workflows.chat"
                onClick={() => useAppStore.getState().openClaudetteChatDrawer()}
              >
                <Icon name="chat" size={14} />
                <span>{t("design_in_chat")}</span>
              </Button>
              <Button size="sm" data-field="workflows.reload" onClick={() => void reload()}>
                {t("reload")}
              </Button>
              <Button size="sm" data-field="workflows.import" onClick={() => setImportOpen(true)}>
                {t("import")}
              </Button>
              <Button size="sm" data-field="workflows.export" onClick={() => exportRows(mine)}>
                {t("export")}
              </Button>
              <Button
                size="sm"
                variant="primary"
                data-field="new"
                disabled={!list}
                onClick={() => {
                  returnTo.current = NEW_BUTTON;
                  startEditing(newEditing(starterWorkflow((list?.workflows ?? []).map((w) => w.id))));
                }}
              >
                <Icon name="add" size={14} />
                <span>{t("new")}</span>
              </Button>
            </div>
          </header>
          {!list && !error && <LoadingLabel />}
          <RunningNow />
          {list && (
            <WorkflowList
              rows={rows}
              list={list}
              bots={botView}
              repositories={repositories}
              repository={repository}
              onOpen={openRow}
              onRun={run}
              onCopied={() => setStatus(t("copied"))}
            />
          )}
        </div>
      </div>
    );
  };

  // The list's heading is the panel header's; a workflow's page has its own.
  return (
    <div ref={page} className={styles.frame} data-testid="workflows-page">
      <PanelHeader
        left={
          open || editing ? (
            <span className={styles.headerTitle}>{t("title")}</span>
          ) : (
            <h1 className={styles.headerTitle}>{t("title")}</h1>
          )
        }
      />
      <p role="status" className={styles.status}>
        {status}
      </p>
      {botsProblem && !editing && (
        <p role="alert" className={styles.notice}>
          {t("bots_problem", { message: revealHidden(botsProblem) })}
        </p>
      )}
      {error && !editing && (
        <div className={`${styles.errorRow} ${styles.notice}`}>
          <span role="alert" className={styles.error}>
            {error}
          </span>
          <Button size="sm" onClick={() => void reload()}>
            {t("reload")}
          </Button>
        </div>
      )}
      {content()}
      {exportInitial && (
        <BundleExportModal initialSelection={exportInitial} onClose={() => setExportInitial(null)} />
      )}
      {importOpen && (
        <BundleImportModal
          onClose={() => setImportOpen(false)}
          onImported={() => {
            void reload();
            setStatus(t("imported"));
          }}
        />
      )}
    </div>
  );
}
