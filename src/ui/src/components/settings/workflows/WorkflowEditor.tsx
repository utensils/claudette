import { useEffect, useId, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  createWorkflowDefinition,
  getWorkflowDefinition,
  updateWorkflowDefinition,
  validateWorkflowDefinition,
} from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import { TASK_STAGES, type TaskStage } from "../../../types/factory";
import {
  ASK_OWNER_TARGET,
  type ListedWorkflow,
  type WorkflowDefinition,
  type WorkflowDefinitionError,
  type WorkflowReport,
  type WorkflowStep,
} from "../../../types/workflowDefinitions";
import { factoryErrorCode, factoryErrorMessage } from "../../../utils/factoryError";
import { Button, Icon, SegmentedControl } from "../../ui";
import {
  STEP_TYPES,
  cloneWorkflow,
  defaultStepForType,
  formatWorkflowError,
  orderedStepNames,
  type StepType,
} from "./workflowModel";
import styles from "./Workflows.module.css";

export interface WorkflowEditing {
  /** Original id if editing an existing app workflow; `null` when creating a new one. */
  originalId: string | null;
  /** The stored version this edit started from; `null` when creating. */
  revision: string | null;
  definition: WorkflowDefinition;
}

/** An edit of the app workflow `listed`, whose definition is `definition`. */
export function editingOf(listed: ListedWorkflow, definition: WorkflowDefinition): WorkflowEditing {
  return {
    originalId: listed.id,
    revision: listed.revision ?? null,
    definition: cloneWorkflow(definition),
  };
}

interface WorkflowEditorProps {
  editing: WorkflowEditing;
  onSaved: (id: string) => void;
  onCancel: () => void;
}

type EditorMode = "visual" | "json";

const REPORTS: readonly WorkflowReport[] = ["findings", "worker", "plan", "text"];

export function WorkflowEditor({ editing, onSaved, onCancel }: WorkflowEditorProps) {
  const { t } = useTranslation("settings");
  const uid = useId();
  const [mode, setMode] = useState<EditorMode>("visual");
  const [def, setDef] = useState<WorkflowDefinition>(editing.definition);
  const [jsonText, setJsonText] = useState(() => JSON.stringify(editing.definition, null, 2));
  const [jsonParseError, setJsonParseError] = useState<string | null>(null);
  const [issues, setIssues] = useState<WorkflowDefinitionError[]>([]);
  const [validating, setValidating] = useState(false);
  const [saving, setSaving] = useState(false);
  const [revision, setRevision] = useState(editing.revision);
  /** Someone else saved this workflow since it was read. */
  const [changed, setChanged] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [newStepName, setNewStepName] = useState("");
  const [newStepType, setNewStepType] = useState<StepType>("agents");

  const stepNames = useMemo(() => orderedStepNames(def), [def]);

  // Keep JSON text synced whenever structured edits occur in visual mode.
  const applyDef = (next: WorkflowDefinition) => {
    setDef(next);
    setJsonText(JSON.stringify(next, null, 2));
    setJsonParseError(null);
    setSaveError(null);
  };

  useEffect(() => {
    if (jsonParseError) return;
    let cancelled = false;
    setValidating(true);
    const timer = window.setTimeout(() => {
      validateWorkflowDefinition(def)
        .then((result) => {
          if (!cancelled) {
            setIssues(result);
            setValidating(false);
          }
        })
        .catch(() => {
          if (!cancelled) setValidating(false);
        });
    }, 180);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [def, jsonParseError]);

  const handleJsonChange = (text: string) => {
    setJsonText(text);
    setSaveError(null);
    try {
      const parsed = JSON.parse(text) as WorkflowDefinition;
      if (!parsed || typeof parsed !== "object" || typeof parsed.steps !== "object") {
        setJsonParseError("Workflow JSON must be an object with a `steps` map.");
        return;
      }
      setDef(parsed);
      setJsonParseError(null);
    } catch (err) {
      setJsonParseError(err instanceof Error ? err.message : String(err));
    }
  };

  const updateStep = (name: string, nextStep: WorkflowStep) => {
    applyDef({
      ...def,
      steps: {
        ...def.steps,
        [name]: nextStep,
      },
    });
  };

  const removeStep = (name: string) => {
    const rest = { ...def.steps };
    delete rest[name];
    const remaining = Object.keys(rest);
    applyDef({
      ...def,
      start: def.start === name ? (remaining[0] ?? "") : def.start,
      steps: rest,
    });
  };

  const addStep = () => {
    const clean = newStepName.trim() || `${newStepType}_${stepNames.length + 1}`;
    if (def.steps[clean]) {
      setSaveError(`Step "${clean}" already exists.`);
      return;
    }
    applyDef({
      ...def,
      start: def.start || clean,
      steps: {
        ...def.steps,
        [clean]: defaultStepForType(newStepType),
      },
    });
    setNewStepName("");
  };

  const save = async (overwrite = false) => {
    if (jsonParseError || issues.length > 0 || saving) return;
    setSaving(true);
    setSaveError(null);
    try {
      const saved =
        editing.originalId === null
          ? await createWorkflowDefinition(def)
          : await updateWorkflowDefinition(
              editing.originalId,
              def,
              overwrite ? { overwrite } : { baseRevision: revision },
            );
      onSaved(saved.id);
    } catch (err) {
      if (factoryErrorCode(err) === "workflow_changed") setChanged(true);
      else setSaveError(factoryErrorMessage(err));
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
      setSaveError(t("workflows_changed_gone"));
      return;
    }
    const latest = editingOf(listed, listed.definition);
    applyDef(latest.definition);
    setRevision(latest.revision);
    setChanged(false);
  };

  const canSave = !saving && !validating && !jsonParseError && issues.length === 0 && def.id.trim() !== "";

  return (
    <div className={styles.page} data-testid="workflow-editor">
      <div className={styles.headerRow}>
        <div>
          <h3 className={styles.groupTitle}>
            {editing.originalId
              ? t("workflows_edit_title", "Edit workflow")
              : t("workflows_new_title", "New workflow")}
          </h3>
          <p className={styles.hint}>
            {t(
              "workflows_editor_hint",
              "Configure named steps and transitions visually or edit the raw version-1 JSON.",
            )}
          </p>
        </div>
        <div className={styles.headerActions}>
          <SegmentedControl<EditorMode>
            aria-label={t("workflows_editor_mode", "Editor mode")}
            value={mode}
            onChange={(next) => {
              if (next === "json") setJsonText(JSON.stringify(def, null, 2));
              setMode(next);
            }}
            options={[
              { value: "visual", label: t("workflows_mode_visual", "Steps") },
              { value: "json", label: t("workflows_mode_json", "JSON") },
            ]}
          />
          <Button
            size="sm"
            variant="ghost"
            onClick={() => useAppStore.getState().openClaudetteChatDrawer()}
          >
            <Icon name="workflow" size={14} />
            <span>{t("workflows_design_in_chat", "Design in Claudette Chat")}</span>
          </Button>
        </div>
      </div>

      {mode === "visual" ? (
        <>
          <div className={styles.stepGrid}>
            <div>
              <label className={styles.label} htmlFor={`${uid}-id`}>
                {t("workflows_field_id", "Workflow ID")}
              </label>
              <input
                id={`${uid}-id`}
                className={styles.input}
                data-field="workflow.id"
                value={def.id}
                maxLength={80}
                onChange={(e) => applyDef({ ...def, id: e.target.value })}
              />
            </div>

            <div>
              <label className={styles.label} htmlFor={`${uid}-start`}>
                {t("workflows_field_start", "Start step")}
              </label>
              <select
                id={`${uid}-start`}
                className={styles.select}
                data-field="workflow.start"
                value={def.start}
                onChange={(e) => applyDef({ ...def, start: e.target.value })}
              >
                {stepNames.map((name) => (
                  <option key={name} value={name}>
                    {name}
                  </option>
                ))}
              </select>
            </div>

            <div>
              <label className={styles.label} htmlFor={`${uid}-retry`}>
                {t("workflows_field_retry", "Default retries on failure")}
              </label>
              <input
                id={`${uid}-retry`}
                type="number"
                min={0}
                max={10}
                className={styles.input}
                value={def.defaults?.failed?.retry ?? 1}
                onChange={(e) =>
                  applyDef({
                    ...def,
                    defaults: {
                      failed: {
                        retry: Math.max(0, Number(e.target.value) || 0),
                        then: def.defaults?.failed?.then || ASK_OWNER_TARGET,
                      },
                    },
                  })
                }
              />
            </div>

            <div>
              <label className={styles.label} htmlFor={`${uid}-then`}>
                {t("workflows_field_failed_then", "When retries exhaust")}
              </label>
              <select
                id={`${uid}-then`}
                className={styles.select}
                value={def.defaults?.failed?.then ?? ASK_OWNER_TARGET}
                onChange={(e) =>
                  applyDef({
                    ...def,
                    defaults: {
                      failed: {
                        retry: def.defaults?.failed?.retry ?? 1,
                        then: e.target.value,
                      },
                    },
                  })
                }
              >
                <option value={ASK_OWNER_TARGET}>{ASK_OWNER_TARGET}</option>
                {stepNames.map((name) => (
                  <option key={name} value={name}>
                    {name}
                  </option>
                ))}
              </select>
            </div>
          </div>

          <div className={styles.group}>
            <h4 className={styles.groupTitle}>
              {t("workflows_steps_heading", "Steps ({{count}})", { count: stepNames.length })}
            </h4>
            <ul className={styles.stepList}>
              {stepNames.map((name) => {
                const step = def.steps[name];
                if (!step) return null;
                return (
                  <StepEditorRow
                    key={name}
                    name={name}
                    step={step}
                    allStepNames={stepNames}
                    onChange={(next) => updateStep(name, next)}
                    onRemove={() => removeStep(name)}
                  />
                );
              })}
            </ul>
          </div>

          <div className={styles.toolbar}>
            <input
              className={styles.repoSelect}
              placeholder={t("workflows_new_step_placeholder", "New step name…")}
              value={newStepName}
              data-field="workflow.new-step-name"
              onChange={(e) => setNewStepName(e.target.value)}
            />
            <select
              className={styles.repoSelect}
              value={newStepType}
              data-field="workflow.new-step-type"
              onChange={(e) => setNewStepType(e.target.value as StepType)}
            >
              {STEP_TYPES.map((st) => (
                <option key={st} value={st}>
                  {st}
                </option>
              ))}
            </select>
            <Button size="sm" data-field="workflow.add-step" onClick={addStep}>
              <Icon name="add" size={14} />
              <span>{t("workflows_add_step", "Add step")}</span>
            </Button>
          </div>
        </>
      ) : (
        <div className={styles.group}>
          <label className={styles.label} htmlFor={`${uid}-json`}>
            {t("workflows_raw_json", "Workflow JSON")}
          </label>
          <textarea
            id={`${uid}-json`}
            className={styles.codeArea}
            data-field="workflow.json"
            rows={18}
            spellCheck={false}
            value={jsonText}
            onChange={(e) => handleJsonChange(e.target.value)}
          />
        </div>
      )}

      {jsonParseError && (
        <p className={styles.fieldError} role="alert">
          {jsonParseError}
        </p>
      )}
      {issues.length > 0 && (
        <div role="alert" data-testid="workflow-validation-errors">
          {issues.map((issue, idx) => (
            <p key={idx} className={styles.fieldError}>
              {formatWorkflowError(issue)}
            </p>
          ))}
        </div>
      )}
      {saveError && (
        <p className={styles.fieldError} role="alert">
          {saveError}
        </p>
      )}

      {changed && (
        <div className={styles.foot}>
          <span className={styles.fieldError} role="alert">
            {t("workflows_changed")}
          </span>
          <Button size="sm" data-field="workflow.reload" onClick={() => void reload()}>
            {t("workflows_changed_reload")}
          </Button>
          <Button
            size="sm"
            variant="destructive"
            disabled={!canSave}
            data-field="workflow.overwrite"
            onClick={() => void save(true)}
          >
            {t("workflows_changed_overwrite")}
          </Button>
        </div>
      )}

      <div className={styles.foot}>
        <Button
          size="sm"
          variant="primary"
          disabled={!canSave || changed}
          data-field="workflow.save"
          onClick={() => void save()}
        >
          {saving ? t("workflows_saving", "Saving…") : t("workflows_save", "Save workflow")}
        </Button>
        <Button size="sm" variant="ghost" data-field="workflow.cancel" onClick={onCancel}>
          {t("common:cancel", "Cancel")}
        </Button>
      </div>
    </div>
  );
}

function StepEditorRow({
  name,
  step,
  allStepNames,
  onChange,
  onRemove,
}: {
  name: string;
  step: WorkflowStep;
  allStepNames: string[];
  onChange: (next: WorkflowStep) => void;
  onRemove: () => void;
}) {
  const { t } = useTranslation("settings");
  const outcomes = "on" in step && step.on ? Object.entries(step.on) : [];

  const setOutcomes = (nextEntries: [string, string][]) => {
    if (step.type === "end") return;
    const nextOn: Record<string, string> = {};
    for (const [k, v] of nextEntries) {
      if (k.trim()) nextOn[k.trim()] = v;
    }
    onChange({ ...step, on: nextOn });
  };

  return (
    <li className={styles.stepCard} data-step={name}>
      <div className={styles.stepHead}>
        <div className={styles.rowTitleLine}>
          <span className={styles.rowId}>{name}</span>
          <span className={styles.badge}>{step.type}</span>
        </div>
        <Button size="sm" variant="ghost" onClick={onRemove} aria-label={`Remove step ${name}`}>
          <Icon name="delete" size={14} />
        </Button>
      </div>

      <div className={styles.stepGrid}>
        <div>
          <label className={styles.label}>{t("workflows_step_stage", "Stage")}</label>
          <select
            className={styles.select}
            value={step.stage}
            onChange={(e) => onChange({ ...step, stage: e.target.value as TaskStage })}
          >
            {TASK_STAGES.map((stage) => (
              <option key={stage} value={stage}>
                {stage}
              </option>
            ))}
          </select>
        </div>

        {step.type === "agents" && (
          <>
            <div>
              <label className={styles.label}>
                {t("workflows_step_bots", "Bot handles (comma-separated)")}
              </label>
              <input
                className={styles.input}
                placeholder="reviewer, docs-reviewer"
                value={(step.use ?? []).join(", ")}
                onChange={(e) => {
                  const list = e.target.value
                    .split(",")
                    .map((s) => s.trim())
                    .filter(Boolean);
                  onChange({
                    ...step,
                    use: list.length > 0 ? list : undefined,
                    choose: list.length > 0 ? undefined : step.choose,
                  });
                }}
              />
            </div>

            <div>
              <label className={styles.label}>
                {t("workflows_step_choose", "Or Lua decision plugin")}
              </label>
              <input
                className={styles.input}
                placeholder="lua:review-router"
                value={step.choose ?? ""}
                onChange={(e) => {
                  const v = e.target.value.trim();
                  onChange({
                    ...step,
                    choose: v || undefined,
                    use: v ? undefined : step.use,
                  });
                }}
              />
            </div>

            <div>
              <label className={styles.label}>{t("workflows_step_access", "Access")}</label>
              <select
                className={styles.select}
                value={step.access ?? "read"}
                onChange={(e) =>
                  onChange({ ...step, access: e.target.value as "read" | "write" })
                }
              >
                <option value="read">read</option>
                <option value="write">write</option>
              </select>
            </div>

            <div>
              <label className={styles.label}>{t("workflows_step_report", "Report")}</label>
              <select
                className={styles.select}
                value={step.report ?? ""}
                onChange={(e) => {
                  const val = e.target.value as WorkflowReport | "";
                  onChange({
                    ...step,
                    report: val || undefined,
                    combine: val === "findings" ? "findings" : undefined,
                  });
                }}
              >
                <option value="">(default)</option>
                {REPORTS.map((r) => (
                  <option key={r} value={r}>
                    {r}
                  </option>
                ))}
              </select>
            </div>

            <div>
              <label className={styles.label}>{t("workflows_step_max_rounds", "Max rounds")}</label>
              <input
                type="number"
                min={1}
                max={10}
                className={styles.input}
                placeholder="unlimited"
                value={step.max_rounds ?? ""}
                onChange={(e) => {
                  const raw = e.target.value.trim();
                  const num = raw ? Number(raw) : null;
                  onChange({
                    ...step,
                    max_rounds: num && Number.isFinite(num) ? Math.trunc(num) : undefined,
                    exhausted: num ? step.exhausted : undefined,
                  });
                }}
              />
            </div>
          </>
        )}

        {step.type === "command" && (
          <>
            <div>
              <label className={styles.label}>{t("workflows_step_command", "Command args")}</label>
              <input
                className={styles.input}
                placeholder="make check"
                value={step.run.join(" ")}
                onChange={(e) =>
                  onChange({
                    ...step,
                    run: e.target.value
                      .split(/\s+/)
                      .map((s) => s.trim())
                      .filter(Boolean),
                  })
                }
              />
            </div>
            <div>
              <label className={styles.label}>
                {t("workflows_step_approval", "Requires commit approval")}
              </label>
              <select
                className={styles.select}
                value={step.needs_approval === false ? "no" : "yes"}
                onChange={(e) =>
                  onChange({ ...step, needs_approval: e.target.value === "yes" })
                }
              >
                <option value="yes">yes</option>
                <option value="no">no</option>
              </select>
            </div>
          </>
        )}

        {step.type === "scm" && (
          <>
            <div>
              <label className={styles.label}>{t("workflows_step_action", "SCM action")}</label>
              <input
                className={styles.input}
                placeholder="create_pull_request"
                value={step.action}
                onChange={(e) => onChange({ ...step, action: e.target.value })}
              />
            </div>
            <div>
              <label className={styles.label}>
                {t("workflows_step_approval", "Requires commit approval")}
              </label>
              <select
                className={styles.select}
                value={step.needs_approval === false ? "no" : "yes"}
                onChange={(e) =>
                  onChange({ ...step, needs_approval: e.target.value === "yes" })
                }
              >
                <option value="yes">yes</option>
                <option value="no">no</option>
              </select>
            </div>
          </>
        )}
      </div>

      {step.type !== "end" && (
        <div className={styles.group}>
          <span className={styles.label}>{t("workflows_step_transitions", "Transitions (on)")}</span>
          {outcomes.map(([outcome, target], index) => (
            <div key={`${outcome}-${index}`} className={styles.outcomeRow}>
              <input
                className={`${styles.input} ${styles.outcomeKey}`}
                value={outcome}
                placeholder="outcome"
                onChange={(e) => {
                  const next = outcomes.map(
                    ([k, v], i): [string, string] => (i === index ? [e.target.value, v] : [k, v]),
                  );
                  setOutcomes(next);
                }}
              />
              <span>→</span>
              <select
                className={`${styles.select} ${styles.outcomeTarget}`}
                value={target}
                onChange={(e) => {
                  const next = outcomes.map(
                    ([k, v], i): [string, string] => (i === index ? [k, e.target.value] : [k, v]),
                  );
                  setOutcomes(next);
                }}
              >
                <option value={ASK_OWNER_TARGET}>{ASK_OWNER_TARGET}</option>
                {allStepNames.map((n) => (
                  <option key={n} value={n}>
                    {n}
                  </option>
                ))}
              </select>
              <Button
                size="sm"
                variant="ghost"
                onClick={() => setOutcomes(outcomes.filter((_, i) => i !== index))}
              >
                <Icon name="remove" size={14} />
              </Button>
            </div>
          ))}
          <div>
            <Button
              size="sm"
              variant="ghost"
              onClick={() =>
                setOutcomes([...outcomes, ["next", allStepNames[0] ?? ASK_OWNER_TARGET]])
              }
            >
              <Icon name="add" size={14} />
              <span>{t("workflows_add_transition", "Add transition")}</span>
            </Button>
          </div>
        </div>
      )}
    </li>
  );
}
