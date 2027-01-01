import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useShallow } from "zustand/react/shallow";
import { NEW_WORKSPACE, type WorkflowStartForm } from "../../../stores/slices/workflowStartSlice";
import { useAppStore } from "../../../stores/useAppStore";
import type { WorkflowStartProblem } from "../../../types/workflowRuns";
import { stepTitle } from "../../../utils/readableName";
import { revealHidden } from "../../../utils/revealInvisible";
import { Modal } from "../../modals/Modal";
import { Button, Icon } from "../../ui";
import { IconStrip } from "../page/IconStrip";
import { localized, rowsOf, stripOf, titleOf } from "../page/pageModel";
import { readWorkflow } from "../map";
import { openWorkflowRun } from "../run/openWorkflowRun";
import { ApproveCommands } from "./ApproveCommands";
import { CheckCommandField } from "./CheckCommandField";
import { ProblemList } from "./ProblemList";
import type { ProblemFix } from "./problems";
import { askSentences, pushesUnasked, startable } from "./startModel";
import { startFromForm } from "./startRun";
import { useStartCheck, useWorkflowChoices } from "./useStartData";
import styles from "./Start.module.css";

/** Ask for a workflow: what it should do, where, and what speaks against it. */
export function StartWorkflowModal() {
  const form = useAppStore((s) => s.workflowStart);
  return form ? <StartForm form={form} /> : null;
}

function StartForm({ form }: { form: WorkflowStartForm }) {
  const { t } = useTranslation("workflows");
  const { t: tMap } = useTranslation("workflowMap");
  const { t: tCommon } = useTranslation("common");
  const closeModal = useAppStore((s) => s.closeModal);
  const update = useAppStore((s) => s.updateWorkflowStart);
  const repositories = useAppStore(
    useShallow((s) => s.repositories.filter((r) => !r.remote_connection_id)),
  );
  const workspaces = useAppStore(
    useShallow((s) =>
      s.workspaces.filter(
        (w) =>
          w.repository_id === form.repositoryId &&
          w.status === "Active" &&
          !w.remote_connection_id,
      ),
    ),
  );
  const [reload, setReload] = useState(0);
  const [again, setAgain] = useState(0);
  const [approving, setApproving] = useState(false);
  /** How often commands were approved here. */
  const [approved, setApproved] = useState(0);
  // The button that opened the approval is gone with the problem it fixed.
  const requestField = useRef<HTMLTextAreaElement>(null);
  useEffect(() => {
    if (approved > 0) requestField.current?.focus();
  }, [approved]);

  const choices = useWorkflowChoices(form.repositoryId, reload);
  const offered = useMemo(() => (choices?.workflows ?? []).filter(startable), [choices]);
  const titles = offered.map((w) => revealHidden(titleOf(localized(t, w.source, w.definition!), w)));
  const optionText = (i: number) => {
    const alike = (j: number) => titles[j] === titles[i] && j !== i;
    if (!titles.some((_, j) => alike(j))) return titles[i];
    const { source, id } = offered[i];
    const from = `${titles[i]} (${t(`source.${source}`)})`;
    const sameSource = offered.some((w, j) => alike(j) && w.source === source);
    return sameSource ? `${from} · ${revealHidden(id)}` : from;
  };
  const listed = offered.find(
    (w) => w.source === form.workflow?.source && w.id === form.workflow?.id,
  );
  const definition = useMemo(
    () => (listed?.definition ? localized(t, listed.source, listed.definition) : null),
    [t, listed],
  );
  const title = listed && definition ? revealHidden(titleOf(definition, listed)) : null;
  const strip = useMemo(
    () => (definition ? stripOf(tMap, readWorkflow(definition)) : []),
    [tMap, definition],
  );

  const check = useStartCheck(form, listed, again);
  const found = form.refused ?? check.found;
  const problems = found?.problems ?? [];
  const stepName = (id: string) => {
    const step = definition?.steps[id];
    return revealHidden(step ? stepTitle(id, step) : id);
  };

  /** A changed input: what the last start met no longer holds. */
  const change = (changes: Partial<WorkflowStartForm>) =>
    update({ ...changes, refused: null, error: null });
  const recheck = () => {
    change({});
    setAgain((n) => n + 1);
  };

  const showWorkspace = () => {
    const store = useAppStore.getState();
    if (form.where !== NEW_WORKSPACE) store.selectWorkspace(form.where);
    store.closeWorkflows();
    closeModal();
    store.addToast(t("start.kept"));
  };
  const openSettingsSection = (go: () => void) => {
    closeModal();
    go();
    useAppStore.getState().addToast(t("start.kept"));
  };
  const fix = (what: ProblemFix, problem: WorkflowStartProblem) => {
    const store = useAppStore.getState();
    switch (what) {
      case "open_workspace":
        return showWorkspace();
      case "open_run":
        if (!problem.run) return recheck();
        closeModal();
        return openWorkflowRun(problem.run);
      case "new_chat":
        return change({ chat: null });
      case "reload":
        change({});
        setReload((n) => n + 1);
        return setAgain((n) => n + 1);
      case "open_workflow": {
        if (!listed) return;
        const row = rowsOf(choices?.workflows ?? []).find((r) => r.listed === listed);
        closeModal();
        store.openWorkflows();
        store.setWorkflowsRepositoryId(form.repositoryId);
        return store.selectWorkflow(row?.key ?? null);
      }
      case "new_workspace":
        return change({ where: NEW_WORKSPACE, chat: null, madeWorkspaceId: null });
      case "approve_commands":
        // Nothing to show: ask again what stands in the way.
        return found?.approval ? setApproving(true) : recheck();
      case "reset_command": {
        const commands = { ...form.commands };
        if (problem.step !== null) delete commands[problem.step];
        return change({ commands });
      }
      case "create_bot": {
        const step = problem.step === null ? undefined : listed?.definition?.steps[problem.step];
        const edits = step?.type === "agents" && step.access === "write";
        return openSettingsSection(() => store.requestNewBot(problem.bot ?? "", edits));
      }
      case "bot_settings":
        return openSettingsSection(() => store.openSettings("bots"));
      case "plugin_settings":
        return openSettingsSection(() => store.openSettings("plugins"));
    }
  };

  const ready =
    !!listed &&
    !!form.request.trim() &&
    !form.starting &&
    !check.checking &&
    !approving &&
    problems.length === 0;

  return (
    <Modal
      title={title ? t("start.title", { title }) : t("start.title_pick")}
      onClose={closeModal}
      wide
      bodyScroll
    >
      <form
        className={styles.form}
        data-testid="start-workflow"
        onSubmit={(e) => {
          e.preventDefault();
          if (ready && listed) void startFromForm(listed);
        }}
      >
        {strip.length > 0 && <IconStrip steps={strip} />}
        <label className={styles.field}>
          <span className={styles.label}>{t("start.workflow")}</span>
          <select
            className={styles.input}
            data-field="start.workflow"
            value={listed ? `${listed.source}:${listed.id}` : ""}
            disabled={form.starting}
            onChange={(e) => {
              const next = offered.find((w) => `${w.source}:${w.id}` === e.target.value);
              if (next) change({ workflow: { source: next.source, id: next.id }, commands: {} });
            }}
          >
            <option value="" disabled>
              {choices ? t("start.pick_workflow") : tCommon("loading_label")}
            </option>
            {offered.map((w, i) => (
              <option key={`${w.source}:${w.id}`} value={`${w.source}:${w.id}`}>
                {optionText(i)}
              </option>
            ))}
          </select>
        </label>
        <label className={styles.field}>
          <span className={styles.label}>{t("start.request")}</span>
          <textarea
            ref={requestField}
            className={styles.input}
            data-field="start.request"
            rows={4}
            autoFocus
            value={form.request}
            disabled={form.starting}
            onChange={(e) => update({ request: e.target.value })}
          />
        </label>
        {form.earlier && (
          <div className={styles.field}>
            <span className={styles.hint}>{t("start.earlier")}</span>
            <pre className={styles.command}>{revealHidden(form.earlier)}</pre>
            <span>
              <Button
                size="sm"
                data-field="start.add_earlier"
                onClick={() =>
                  update({ request: `${form.earlier}\n${form.request}`.trim(), earlier: null })
                }
              >
                {t("start.add_earlier")}
              </Button>
            </span>
          </div>
        )}
        {repositories.length > 1 && (
          <label className={styles.field}>
            <span className={styles.label}>{t("repository")}</span>
            <select
              className={styles.input}
              data-field="start.repository"
              value={form.repositoryId ?? ""}
              // A repository's own workflow exists only there.
              disabled={form.starting || form.workflow?.source === "repository"}
              onChange={(e) =>
                change({
                  repositoryId: e.target.value,
                  where: NEW_WORKSPACE,
                  chat: null,
                  commands: {},
                  madeWorkspaceId: null,
                })
              }
            >
              {repositories.map((r) => (
                <option key={r.id} value={r.id}>
                  {revealHidden(r.name)}
                </option>
              ))}
            </select>
          </label>
        )}
        <label className={styles.field}>
          <span className={styles.label}>{t("start.where")}</span>
          <select
            className={styles.input}
            data-field="start.where"
            value={form.where}
            disabled={form.starting}
            onChange={(e) => change({ where: e.target.value })}
          >
            <option value={NEW_WORKSPACE}>{t("start.new_workspace")}</option>
            {workspaces.map((w) => (
              <option key={w.id} value={w.id}>
                {revealHidden(w.name)}
              </option>
            ))}
          </select>
        </label>
        {(form.refused?.check_commands ?? check.commands).map((command) => (
          <CheckCommandField
            key={command.step}
            command={command}
            chosen={form.commands[command.step]}
            onChange={(run) => {
              const commands = { ...form.commands };
              if (run) commands[command.step] = run;
              else delete commands[command.step];
              change({ commands });
            }}
          />
        ))}
        {definition && <p className={styles.hint}>{askSentences(t, definition)}</p>}
        {definition && pushesUnasked(definition) && (
          <p className={styles.warning}>{t("start.pushes_unasked")}</p>
        )}
        {form.madeWorkspaceId === form.where && !form.starting && (
          <p className={styles.warning} role="status">
            {t("start.workspace_kept", {
              name: revealHidden(workspaces.find((w) => w.id === form.where)?.name ?? ""),
            })}
          </p>
        )}
        {problems.length > 0 && (
          <ProblemList problems={problems} stepName={stepName} onFix={fix} onRecheck={recheck} />
        )}
        {[form.error, check.error, choices?.error].map(
          (error, i) =>
            error && (
              <p key={i} className={styles.error} role="alert">
                {revealHidden(error)}
              </p>
            ),
        )}
        <div className={styles.actions}>
          <Button
            data-field="start.cancel"
            disabled={form.starting}
            onClick={() => {
              useAppStore.getState().discardWorkflowStart();
              closeModal();
            }}
          >
            {tCommon("cancel")}
          </Button>
          <Button type="submit" variant="primary" data-field="start.run" disabled={!ready}>
            <Icon name="play" size={14} />
            <span>{form.starting ? t("start.starting") : t("start.run")}</span>
          </Button>
        </div>
      </form>
      {approving && found?.approval && listed && (
        <ApproveCommands
          approval={found.approval}
          title={title ?? ""}
          source={listed.source}
          workflowId={listed.id}
          repositoryId={form.repositoryId}
          stepName={stepName}
          onApproved={() => {
            setApproving(false);
            setApproved((n) => n + 1);
            recheck();
          }}
          onClose={() => setApproving(false)}
        />
      )}
    </Modal>
  );
}
