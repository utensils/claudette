import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  createWorkflowDefinition,
  getWorkflowDefinition,
  updateWorkflowDefinition,
} from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import type {
  ListedWorkflow,
  WorkflowDefinition,
  WorkflowDefinitionError,
  WorkflowStartedFrom,
} from "../../../types/workflowDefinitions";
import { useUnsavedEditor } from "../../../hooks/useUnsavedEditor";
import { factoryErrorCode, factoryErrorMessage } from "../../../utils/factoryError";
import { readableName } from "../../../utils/readableName";
import { revealHidden } from "../../../utils/revealInvisible";
import { Modal } from "../../modals/Modal";
import { Button, Icon, SegmentedControl } from "../../ui";
import { readWorkflow, resultName, WorkflowMap, type LineInfo, type StepDecoration } from "../map";
import { issueText } from "../page/issueText";
import type { BotView } from "../page/pageModel";
import { useBesideMap } from "../page/useBesideMap";
import page from "../page/Workflows.module.css";
import { AddStep } from "./AddStep";
import { EditorBoundary } from "./EditorBoundary";
import { EditorPanel } from "./EditorPanel";
import { labelOf } from "./fields";
import { historyOf, record, redo, undo } from "./history";
import { JsonView } from "./JsonView";
import { readJson, sameJson, type JsonProblem } from "./json";
import { lineOfStep } from "./jsonText";
import {
  deleteStep,
  insertAtStart,
  insertOnWay,
  referrersOf,
  stepOf,
  type NewStepKind,
  type Way,
} from "./ops";
import { useUndoKeys } from "./useUndoKeys";
import { useValidation } from "./useValidation";
import styles from "./Editor.module.css";

export interface WorkflowEditing {
  /** Original id if editing an existing app workflow; `null` when creating a new one. */
  originalId: string | null;
  /** The stored version this edit started from; `null` when creating. */
  revision: string | null;
  definition: WorkflowDefinition;
  /** What a new workflow began as. Left out, its commands need an approval. */
  startedFrom?: WorkflowStartedFrom;
  /** It already holds a change that was made before the editor opened. */
  changed?: boolean;
}

/** An edit of the app workflow `listed`, whose definition is `definition`. */
export function editingOf(listed: ListedWorkflow, definition: WorkflowDefinition): WorkflowEditing {
  return {
    originalId: listed.id,
    revision: listed.revision ?? null,
    definition: structuredClone(definition),
  };
}

const PANEL_WIDTH = 300;

type Mode = "map" | "list" | "json";

interface WorkflowEditorProps {
  editing: WorkflowEditing;
  bots: BotView | null;
  onSaved: (id: string) => void;
  onCancel: () => void;
}

/** What was typed in the JSON view, and the definition it last read as. */
interface Typed {
  text: string;
  problem: JsonProblem | null;
  definition: WorkflowDefinition;
}

/** The steps a problem is about; none when it is the whole workflow's. */
function stepsOfIssue(definition: WorkflowDefinition, issue: WorkflowDefinitionError): string[] {
  const named = issue.step ? [issue.step] : (issue.steps ?? []);
  return named.filter((id) => stepOf(definition, id));
}

export function WorkflowEditor({ editing, bots, onSaved, onCancel }: WorkflowEditorProps) {
  const { t } = useTranslation("workflows");
  const { t: tMap } = useTranslation("workflowMap");
  const { t: tCommon } = useTranslation("common");
  const [history, setHistory] = useState(() => historyOf(editing.definition));
  const definition = history.present;
  const [baseline, setBaseline] = useState(editing.definition);
  const [alreadyChanged, setAlreadyChanged] = useState(!!editing.changed);
  const [revision, setRevision] = useState(editing.revision);
  const [mode, setMode] = useState<Mode>("map");
  /** Whether the map fits; the list is shown where it does not. */
  const [canDraw, setCanDraw] = useState(true);
  /** The last of the map and the list, to come back to from JSON. */
  const drawn = useRef<"map" | "list">("map");
  const [typed, setTyped] = useState<Typed | null>(null);
  const [picked, setPicked] = useState<string | null>(editing.definition.start ?? null);
  const [saving, setSaving] = useState(false);
  /** Someone else saved this workflow since it was read. */
  const [conflict, setConflict] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [leaving, setLeaving] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  /** What to focus once the next change is on screen. */
  const focusNext = useRef<string | null>(null);
  const rescueFocus = useRef(false);
  const { split, beside, mapStyle, setMapWidth } = useBesideMap(PANEL_WIDTH);
  const { issues, current } = useValidation(definition);

  const problem = typed?.problem ?? null;
  const locked = saving || !!problem;
  const selected = picked !== null && stepOf(definition, picked) ? picked : null;
  const model = useMemo(() => readWorkflow(definition), [definition]);
  const dirty = !!problem || alreadyChanged || !sameJson(definition, baseline);
  const canSave =
    !saving && !problem && current && issues.length === 0 && definition.id.trim() !== "";

  const apply = (next: WorkflowDefinition, key: string | null = null) => {
    if (saving) return;
    rescueFocus.current = true;
    setSaveError(null);
    setHistory((h) => record(h, next, key, Date.now()));
  };
  const stepBack = (change: typeof undo) => {
    if (locked) return;
    rescueFocus.current = true;
    setHistory(change);
  };
  const undoLast = () => stepBack(undo);
  const redoLast = () => stepBack(redo);
  useUndoKeys(root, undoLast, redoLast);

  useEffect(() => {
    // A change can take away the control it was made with.
    if (!rescueFocus.current) return;
    rescueFocus.current = false;
    const at = document.activeElement;
    if (at && at !== document.body && at.isConnected) return;
    root.current?.querySelector<HTMLElement>('[data-field="panel.heading"]')?.focus();
  }, [history]);
  useEffect(() => {
    if (!focusNext.current) return;
    const target = root.current?.querySelector<HTMLElement>(focusNext.current);
    if (!target) return;
    target.focus();
    focusNext.current = null;
  });
  useEffect(() => {
    if (selected === null) return;
    root.current?.querySelector(`[data-step="${CSS.escape(selected)}"]`)?.scrollIntoView?.({ block: "nearest" });
  }, [selected]);
  useUnsavedEditor(dirty);
  // Reloading the window would lose it too.
  useEffect(() => {
    if (!dirty) return;
    const warn = (e: BeforeUnloadEvent) => {
      e.preventDefault();
      e.returnValue = "";
    };
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty]);

  const titleFor = (kind: NewStepKind) => {
    const taken = new Set(Object.values(definition.steps).map((s) => s.title));
    const base = t(`editor.new_step.${kind}`);
    let title = base;
    for (let n = 2; taken.has(title); n += 1) title = `${base} ${n}`;
    return title;
  };
  const added = (made: { def: WorkflowDefinition; id: string } | null) => {
    if (!made) return;
    apply(made.def);
    setPicked(made.id);
    focusNext.current = '[data-field="step.title"]';
  };
  const addOnWay = (way: Way, kind: NewStepKind) => added(insertOnWay(definition, way, kind, titleFor(kind)));
  const addFirst = (kind: NewStepKind) => added(insertAtStart(definition, kind, titleFor(kind)));
  const remove = (id: string) => {
    const before = referrersOf(definition, id);
    apply(deleteStep(definition, id));
    setPicked(before[0] ?? null);
    focusNext.current = '[data-field="panel.heading"]';
  };
  const choose = (next: Mode) => {
    if (next !== "json") drawn.current = next;
    setMode(next);
  };
  const shown: Mode = mode === "map" && !canDraw ? "list" : mode;
  const show = (id: string | null) => {
    setMode(drawn.current);
    setPicked(id);
    focusNext.current = '[data-field="panel.heading"]';
  };

  const typeJson = (text: string) => {
    if (saving) return;
    setSaveError(null);
    const read = readJson(text);
    if ("problem" in read) {
      setTyped({ text, problem: read.problem, definition });
      return;
    }
    // Spacing alone is no change.
    const next = sameJson(read.definition, definition) ? definition : read.definition;
    apply(next, "json");
    setTyped({ text, problem: null, definition: next });
  };
  const jsonText =
    typed && (typed.problem || typed.definition === definition)
      ? typed.text
      : JSON.stringify(definition, null, 2);

  const save = async (overwrite = false) => {
    if (!canSave) return;
    setSaving(true);
    setSaveError(null);
    try {
      const saved =
        editing.originalId === null
          ? await createWorkflowDefinition(definition, editing.startedFrom ?? null)
          : await updateWorkflowDefinition(
              editing.originalId,
              definition,
              overwrite ? { overwrite } : { baseRevision: revision },
            );
      onSaved(saved.id);
    } catch (err) {
      const changed = factoryErrorCode(err) === "workflow_changed";
      if (changed) setConflict(true);
      else setSaveError(factoryErrorMessage(err));
      // Save was disabled while it ran, and lost the focus by it.
      focusNext.current = `[data-field="workflow.${changed ? "reload" : "save"}"]`;
    } finally {
      setSaving(false);
    }
  };

  /** Continue from the version stored now, dropping the edits here. */
  const reload = async () => {
    if (editing.originalId === null) return;
    setSaveError(null);
    const listed = await getWorkflowDefinition(editing.originalId).catch(() => null);
    if (listed?.source !== "app" || !listed.definition) {
      setSaveError(t("editor.changed_gone"));
      return;
    }
    const latest = editingOf(listed, listed.definition);
    // Nothing to undo back to: that would put the old version over the new one.
    setHistory(historyOf(latest.definition));
    setBaseline(latest.definition);
    setAlreadyChanged(false);
    setRevision(latest.revision);
    setTyped(null);
    setConflict(false);
  };

  const cancel = () => {
    if (saving) return;
    if (dirty) setLeaving(true);
    else onCancel();
  };

  const nameFor = (id: string) => labelOf(definition, id);
  // While the text cannot be read, what was said of an earlier one does not apply.
  const problems = (problem ? [] : issues).map((issue) => ({
    /** The file could not be read, and nothing says where. */
    whole: issue.code === "malformed" && !issue.step,
    steps: stepsOfIssue(definition, issue),
    text: issueText(t, tMap, issue, nameFor),
  }));
  const count = problems.length + (problem ? 1 : 0);
  /** In the JSON view, a problem also says where its step is written. */
  const placed = ({ whole, steps, text }: (typeof problems)[number]) => {
    if (mode !== "json") return text;
    if (whole) return t("editor.whole_file", { problem: text });
    const line = steps[0] ? lineOfStep(jsonText, steps[0]) : null;
    return line ? t("editor.on_line", { line, problem: text }) : text;
  };

  const decorate = (stepId: string): StepDecoration | undefined => {
    const mine = problems.filter((p) => p.steps.includes(stepId)).map((p) => p.text);
    if (mine.length === 0) return undefined;
    return {
      tone: "problem",
      badge: (
        <span className={page.stepProblem} title={mine.join(" ")}>
          <Icon name="warning" size={14} />
          <span className={page.srOnly}>{mine.join(" ")}</span>
        </span>
      ),
    };
  };
  const lineControl = (line: LineInfo) => {
    if (locked || !line.drop || line.from === null) return null;
    const from = line.from;
    const results = line.outcomes.map((o) => resultName(tMap, o)).join(", ");
    return (
      <AddStep
        label={
          line.outcomes.length > 1
            ? t("editor.add_shared", { step: nameFor(from), results })
            : t("editor.add_after", { step: nameFor(from) })
        }
        outcomes={line.outcomes}
        onAdd={(kind, outcomes) => addOnWay({ from, outcomes }, kind)}
      />
    );
  };

  const failedPart = {
    definition,
    message: t("editor.failed"),
    action: t("editor.failed_open"),
    onJson: () => setMode("json"),
  };
  const panel = (
    <EditorBoundary {...failedPart}>
      <EditorPanel
        definition={definition}
        model={model}
        selected={selected}
        problems={problems
          .filter((p) => (selected === null ? p.steps.length === 0 : p.steps.includes(selected)))
          .map((p) => p.text)}
        locked={locked}
        bots={bots}
        apply={apply}
        onDelete={remove}
        onAddOnWay={addOnWay}
        onAddFirst={addFirst}
      />
    </EditorBoundary>
  );

  const title = definition.title ? revealHidden(definition.title) : readableName(definition.id);

  return (
    <div ref={root} className={page.detailFrame} data-testid="workflow-editor">
      <div className={page.scroll}>
        <div className={page.page}>
          <header className={page.header}>
            <div className={page.headerText}>
              <button
                type="button"
                className={page.back}
                data-field="back"
                disabled={saving}
                onClick={cancel}
              >
                <Icon name="chevron-left" size={14} />
                {t("title")}
              </button>
              <h1 className={page.title}>{title || t("untitled")}</h1>
              {mode !== "json" && <p className={page.lead}>{t("editor.lead")}</p>}
            </div>
            <div className={page.actions}>
              <Button size="sm" data-field="workflow.cancel" disabled={saving} onClick={cancel}>
                {tCommon("cancel")}
              </Button>
              <Button
                size="sm"
                variant="primary"
                data-field="workflow.save"
                disabled={!canSave || conflict}
                onClick={() => void save()}
              >
                {saving ? t("editor.saving") : t("editor.save")}
              </Button>
            </div>
          </header>

          {conflict && (
            <div className={styles.toolbar}>
              <span role="alert" className={page.error}>
                {t("editor.changed")}
              </span>
              <Button size="sm" data-field="workflow.reload" disabled={saving} onClick={() => void reload()}>
                {t("editor.changed_reload")}
              </Button>
              <Button
                size="sm"
                variant="destructive"
                disabled={!canSave}
                data-field="workflow.overwrite"
                onClick={() => void save(true)}
              >
                {t("editor.changed_overwrite")}
              </Button>
            </div>
          )}
          {saveError && (
            <p role="alert" className={page.error}>
              {saveError}
            </p>
          )}

          <div className={styles.toolbar}>
            <SegmentedControl<Mode>
              size="sm"
              aria-label={t("editor.mode")}
              value={shown}
              onChange={choose}
              options={[
                { value: "map", label: tMap("view_map"), disabled: !canDraw },
                { value: "list", label: tMap("view_list") },
                { value: "json", label: t("editor.json") },
              ]}
            />
            {/* aria-disabled, not disabled: focus stays on the button. */}
            <Button
              size="sm"
              variant="ghost"
              data-field="workflow.undo"
              aria-disabled={locked || history.past.length === 0}
              onClick={undoLast}
            >
              <Icon name="undo" size={14} />
              <span>{t("editor.undo")}</span>
            </Button>
            <Button
              size="sm"
              variant="ghost"
              data-field="workflow.redo"
              aria-disabled={locked || history.future.length === 0}
              onClick={redoLast}
            >
              <Icon name="repeat" size={14} />
              <span>{t("editor.redo")}</span>
            </Button>
            <Button
              size="sm"
              variant="ghost"
              data-field="workflow.settings"
              aria-pressed={mode !== "json" && selected === null}
              onClick={() => show(null)}
            >
              <Icon name="adjust" size={14} />
              <span>{t("editor.settings")}</span>
            </Button>
            <p role="status" className={styles.count}>
              {count > 0 && (
                <>
                  <Icon name="warning" size={14} />
                  {t("editor.to_fix", { count })}
                </>
              )}
            </p>
          </div>

          {problems.length > 0 && (
            <ul className={styles.problems} data-testid="workflow-validation-errors">
              {problems.map((p, i) => (
                <li key={i}>
                  <button type="button" className={styles.problem} data-field="problem" onClick={() => show(p.steps[0] ?? null)}>
                    <Icon name="warning" size={14} />
                    <span>{placed(p)}</span>
                  </button>
                </li>
              ))}
            </ul>
          )}

          {mode === "json" ? (
            <JsonView
              text={jsonText}
              problem={problem}
              readOnly={saving}
              onChange={typeJson}
              onDiscard={() => {
                setTyped(null);
                focusNext.current = '[data-field="workflow.json"]';
              }}
            />
          ) : (
            <>
              {problem && (
                <p role="alert" className={styles.problem}>
                  <Icon name="warning" size={14} />
                  <span>{t("editor.json_broken")}</span>
                </p>
              )}
              <div ref={split} className={page.split}>
                <div style={mapStyle}>
                  <EditorBoundary {...failedPart}>
                    <WorkflowMap
                      view={mode}
                      onCanDraw={setCanDraw}
                      definition={definition}
                    selectedStep={selected}
                    onSelectStep={setPicked}
                    onMapWidth={setMapWidth}
                    decorateStep={decorate}
                    lineControl={lineControl}
                    />
                  </EditorBoundary>
                </div>
                {beside && panel}
              </div>
            </>
          )}

          <div className={styles.ask}>
            <span>{t("editor.ask_hint")}</span>
            <Button
              size="sm"
              data-field="workflow.chat"
              onClick={() => useAppStore.getState().openClaudetteChatDrawer()}
            >
              <Icon name="chat" size={14} />
              <span>{t("editor.ask")}</span>
            </Button>
          </div>
        </div>
      </div>
      {mode !== "json" && !beside && (
        <div className={`${page.dock} ${styles.dock}`} data-testid="step-dock">
          {panel}
        </div>
      )}
      {leaving && (
        <Modal title={t("editor.leave_title")} onClose={() => setLeaving(false)}>
          <p>{t("editor.leave_body")}</p>
          <div className={styles.answers}>
            <Button size="sm" autoFocus data-field="leave.keep" onClick={() => setLeaving(false)}>
              {t("editor.leave_keep")}
            </Button>
            <Button size="sm" variant="destructive" data-field="leave.discard" onClick={onCancel}>
              {t("editor.leave_discard")}
            </Button>
          </div>
        </Modal>
      )}
    </div>
  );
}
