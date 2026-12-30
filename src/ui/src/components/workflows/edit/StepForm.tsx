import { useState } from "react";
import { useTranslation } from "react-i18next";
import { TASK_STAGES } from "../../../types/factory";
import type { WorkflowDefinition } from "../../../types/workflowDefinitions";
import { revealHidden } from "../../../utils/revealInvisible";
import { Button, Icon, SegmentedControl, Switch } from "../../ui";
import { nameOf, resultName } from "../map";
import type { BotView } from "../page/pageModel";
import { AddStep } from "./AddStep";
import { BotsField } from "./BotsField";
import { CommandField } from "./CommandField";
import { Field, labelOf, TargetSelect } from "./fields";
import {
  reportOutcomes,
  resolveTarget,
  setRoute,
  setStepKey,
  setStepWork,
  type NewStepKind,
  type Target,
  type Way,
} from "./ops";
import styles from "./Editor.module.css";

const ROUNDS = Array.from({ length: 10 }, (_, i) => i + 1);
const REPORTS = ["findings", "worker", "plan", "text"] as const;
/** The answers Claudette has words for; a gate may offer any other too. */
const ANSWERS = ["approve", "revise", "request_changes", "accept", "one_more", "stop"];
const PULL_REQUEST = "create_pull_request";

export interface StepFormProps {
  definition: WorkflowDefinition;
  stepId: string;
  bots: BotView | null;
  /** `key` names a change that goes on, so that undo takes it in one step. */
  apply: (next: WorkflowDefinition, key?: string | null) => void;
  onDelete: () => void;
  onAddOnWay: (way: Way, kind: NewStepKind) => void;
}

/** The selected step, to change. */
export function StepForm({ definition, stepId, bots, apply, onDelete, onAddOnWay }: StepFormProps) {
  const { t } = useTranslation("workflows");
  const { t: tMap } = useTranslation("workflowMap");
  const { t: tFactory } = useTranslation("factory");
  const [answer, setAnswer] = useState("");
  const step = definition.steps[stepId];
  const set = (key: string, value: unknown, merge = false) =>
    apply(setStepKey(definition, stepId, key, value), merge ? `${key}:${stepId}` : null);
  const known = ["agents", "gate", "command", "scm", "end"].includes(step.type);

  const route = (outcome: string, target: Target | null) => {
    if (target === null) return apply(setRoute(definition, stepId, outcome, null));
    const end = target === "new_done" ? t("editor.end_done") : t("editor.end_stopped");
    const made = resolveTarget(definition, target, end);
    apply(setRoute(made.def, stepId, outcome, made.id));
  };

  const on: Record<string, string> = step.type === "end" ? {} : (step.on ?? {});
  const fixed =
    step.type === "agents"
      ? reportOutcomes(step)
      : step.type === "command"
        ? ["passed", "failed"]
        : step.type === "scm" && step.action === PULL_REQUEST
          ? ["created"]
          : [];
  const results = [...fixed, ...Object.keys(on).filter((o) => !fixed.includes(o))];
  /** Whether this kind of step can ever have `outcome`. */
  const impossible = (outcome: string) =>
    (step.type === "agents" || step.type === "command") && !fixed.includes(outcome);
  const addAnswer = (outcome: string) => {
    if (!outcome || Object.hasOwn(on, outcome)) return;
    apply(setRoute(definition, stepId, outcome, "ask_owner"));
    setAnswer("");
  };

  const approves =
    step.type === "gate" && (!!step.requires || step.stage === "awaiting_approval");
  const evidence = Object.entries(definition.steps)
    .filter(
      ([, s]) =>
        (s.type === "command" && s.needs_approval === false) ||
        (s.type === "agents" && s.report === "findings"),
    )
    .map(([id]) => id);

  return (
    <>
      <Field label={t("editor.name")}>
        {(id) => (
          <input
            id={id}
            className={styles.input}
            data-field="step.title"
            value={step.title ?? ""}
            placeholder={nameOf(stepId)}
            onChange={(e) => set("title", e.target.value || undefined, true)}
          />
        )}
      </Field>

      {step.type === "agents" && (
        <>
          <BotsField
            step={step}
            bots={bots}
            onUse={(use) => set("use", use)}
            onChoose={(choose, typing) => {
              let next = setStepKey(definition, stepId, "choose", choose);
              // One or the other: a step with both cannot be used.
              next = setStepKey(next, stepId, "use", choose === undefined ? [] : undefined);
              apply(next, typing ? `choose:${stepId}` : null);
            }}
          />
          <div className={styles.field}>
            <span className={styles.label}>{t("editor.they_can")}</span>
            <SegmentedControl<"write" | "read">
              size="sm"
              aria-label={t("editor.they_can")}
              value={step.access === "write" ? "write" : "read"}
              onChange={(v) => apply(setStepWork(definition, stepId, "access", v))}
              options={[
                { value: "write", label: t("editor.edit_files") },
                { value: "read", label: t("editor.only_read") },
              ]}
            />
          </div>
          <Field label={t("editor.report")}>
            {(id) => (
              <select
                id={id}
                className={styles.input}
                data-field="step.report"
                value={step.report ?? ""}
                onChange={(e) => apply(setStepWork(definition, stepId, "report", e.target.value || undefined))}
              >
                <option value="">{t("editor.report_usual")}</option>
                {REPORTS.map((r) => (
                  <option key={r} value={r}>
                    {t(`editor.reports.${r}`)}
                  </option>
                ))}
              </select>
            )}
          </Field>
          <Field label={t("editor.conversation")}>
            {(id) => (
              <select
                id={id}
                className={styles.input}
                data-field="step.session"
                value={step.session ? `s:${step.session}` : ""}
                onChange={(e) => set("session", e.target.value ? e.target.value.slice(2) : undefined)}
              >
                <option value="">{t("editor.new_conversation")}</option>
                {Object.entries(definition.steps)
                  .filter(([other, s]) => (s.type === "agents" && other !== stepId) || other === step.session)
                  .map(([other]) => (
                    <option key={other} value={`s:${other}`}>
                      {t("editor.continue_from", { step: labelOf(definition, other) })}
                    </option>
                  ))}
                {step.session && !Object.hasOwn(definition.steps, step.session) && (
                  <option value={`s:${step.session}`}>
                    {t("panel.missing_step", { step: revealHidden(step.session) })}
                  </option>
                )}
              </select>
            )}
          </Field>
          <Field label={t("editor.rounds")} hint={step.max_rounds ? undefined : t("editor.rounds_hint")}>
            {(id) => (
              <select
                id={id}
                className={styles.input}
                data-field="step.rounds"
                value={step.max_rounds ?? ""}
                onChange={(e) => {
                  const max = e.target.value ? Number(e.target.value) : undefined;
                  let next = setStepKey(definition, stepId, "max_rounds", max);
                  // Where to go past a limit means nothing without one.
                  if (max === undefined) next = setStepKey(next, stepId, "exhausted", undefined);
                  apply(next);
                }}
              >
                <option value="">{t("editor.no_limit")}</option>
                {step.max_rounds != null && !ROUNDS.includes(step.max_rounds) && (
                  <option value={step.max_rounds}>{step.max_rounds}</option>
                )}
                {ROUNDS.map((n) => (
                  <option key={n} value={n}>
                    {t("editor.times", { count: n })}
                  </option>
                ))}
              </select>
            )}
          </Field>
        </>
      )}

      {step.type === "command" && (
        <CommandField
          run={step.run}
          onChange={(run, key) => apply(setStepKey(definition, stepId, "run", run), key && `${key}:${stepId}`)}
        />
      )}

      {step.type === "scm" && (
        <Field label={t("editor.action")}>
          {(id) => (
            <select
              id={id}
              className={styles.input}
              data-field="step.action"
              value={step.action}
              onChange={(e) => set("action", e.target.value)}
            >
              <option value={PULL_REQUEST}>{t("editor.open_pull_request")}</option>
              {step.action !== PULL_REQUEST && <option value={step.action}>{nameOf(step.action ?? "")}</option>}
            </select>
          )}
        </Field>
      )}

      {(step.type === "command" || step.type === "scm") && (
        <div className={styles.between}>
          <span>{t("editor.needs_approval")}</span>
          <Switch
            label={t("editor.needs_approval")}
            checked={step.needs_approval !== false}
            onChange={(v) => set("needs_approval", v)}
          />
        </div>
      )}

      {step.type === "gate" && approves && (
        <div className={styles.field}>
          <span className={styles.label}>{t("editor.rests_on")}</span>
          <label className={styles.check}>
            <input
              type="checkbox"
              data-field="step.requires.all"
              checked={!step.requires}
              onChange={(e) => set("requires", e.target.checked ? undefined : evidence)}
            />
            {t("editor.rests_on_all")}
          </label>
          {step.requires &&
            [...new Set([...evidence, ...step.requires])].map((required) => (
              <label key={required} className={styles.check}>
                <input
                  type="checkbox"
                  checked={step.requires?.includes(required)}
                  onChange={(e) =>
                    set(
                      "requires",
                      e.target.checked
                        ? [...(step.requires ?? []), required]
                        : step.requires?.filter((r) => r !== required),
                    )
                  }
                />
                {labelOf(definition, required)}
              </label>
            ))}
        </div>
      )}

      {known && (
        <Field label={t("editor.stage")}>
          {(id) => (
            <select
              id={id}
              className={styles.input}
              data-field="step.stage"
              value={step.stage}
              onChange={(e) => set("stage", e.target.value)}
            >
              {!TASK_STAGES.includes(step.stage) && <option value={step.stage}>{t("editor.choose")}</option>}
              {TASK_STAGES.map((stage) => (
                <option key={stage} value={stage}>
                  {tFactory(`stage.${stage}`)}
                </option>
              ))}
            </select>
          )}
        </Field>
      )}

      {!known && <p className={styles.hint}>{t("editor.unknown_step")}</p>}

      {known && step.type !== "end" && (
        <section className={styles.section}>
          <h3 className={styles.label}>{t("editor.then")}</h3>
          {results.map((outcome) => {
            const name = resultName(tMap, outcome);
            const to = Object.hasOwn(on, outcome) ? on[outcome] : undefined;
            return (
              <div key={outcome} className={styles.field}>
                <span>{name}</span>
                <div className={styles.line}>
                  <TargetSelect
                    definition={definition}
                    label={name}
                    field={`step.on.${outcome}`}
                    value={to}
                    unset={fixed.includes(outcome) ? t("editor.not_handled") : undefined}
                    onPick={(target) => route(outcome, target)}
                  />
                  {to !== undefined && (
                    <AddStep
                      field="step.add.way"
                      label={t("editor.add_on_result", { result: name })}
                      outcomes={[outcome]}
                      alignRight
                      onAdd={(kind) => onAddOnWay({ from: stepId, outcomes: [outcome] }, kind)}
                    />
                  )}
                  {to !== undefined && !fixed.includes(outcome) && (
                    <Button
                      size="sm"
                      variant="ghost"
                      data-field={`step.on.${outcome}.remove`}
                      aria-label={t("editor.remove_result", { result: name })}
                      onClick={() => route(outcome, null)}
                    >
                      <Icon name="close" size={12} />
                    </Button>
                  )}
                </div>
                {impossible(outcome) && <span className={styles.hint}>{t("editor.impossible_result")}</span>}
              </div>
            );
          })}
          {step.type === "agents" && step.max_rounds != null && (
            <div className={styles.field}>
              <span>{resultName(tMap, null)}</span>
              <div className={styles.line}>
                <TargetSelect
                  definition={definition}
                  label={resultName(tMap, null)}
                  field="step.exhausted"
                  value={step.exhausted}
                  unset={t("panel.asks_you")}
                  onPick={(target) => {
                    if (target === null) return set("exhausted", undefined);
                    const end = target === "new_done" ? t("editor.end_done") : t("editor.end_stopped");
                    const made = resolveTarget(definition, target, end);
                    apply(setStepKey(made.def, stepId, "exhausted", made.id));
                  }}
                />
                <AddStep
                  field="step.add.way"
                  label={t("editor.add_on_result", { result: resultName(tMap, null) })}
                  outcomes={[null]}
                  alignRight
                  onAdd={(kind) => onAddOnWay({ from: stepId, outcomes: [null] }, kind)}
                />
              </div>
            </div>
          )}
          {(step.type === "gate" || (step.type === "scm" && step.action !== PULL_REQUEST)) && (
            <>
              <select
                className={styles.input}
                data-field="step.answer.pick"
                aria-label={t("editor.add_answer")}
                value=""
                onChange={(e) => addAnswer(e.target.value)}
              >
                <option value="">{t("editor.add_answer")}</option>
                {ANSWERS.filter((a) => !Object.hasOwn(on, a)).map((a) => (
                  <option key={a} value={a}>
                    {resultName(tMap, a)}
                  </option>
                ))}
              </select>
              <form
                className={styles.line}
                onSubmit={(e) => {
                  e.preventDefault();
                  addAnswer(answer.trim());
                }}
              >
                <input
                  className={styles.input}
                  data-field="step.answer.own"
                  aria-label={t("editor.own_answer")}
                  placeholder={t("editor.own_answer")}
                  value={answer}
                  onChange={(e) => setAnswer(e.target.value)}
                />
                <Button size="sm" type="submit">
                  {t("editor.add")}
                </Button>
              </form>
            </>
          )}
        </section>
      )}

      <Button size="sm" variant="ghost" data-field="step.delete" onClick={onDelete}>
        <Icon name="delete" size={14} />
        <span>{t("editor.delete_step")}</span>
      </Button>
    </>
  );
}

