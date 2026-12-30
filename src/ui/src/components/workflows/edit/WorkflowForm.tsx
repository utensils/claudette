import { useTranslation } from "react-i18next";
import { ASK_OWNER_TARGET, type WorkflowDefinition } from "../../../types/workflowDefinitions";
import { readableName } from "../../../utils/readableName";
import { AddStep } from "./AddStep";
import { Field, labelOf, TargetSelect } from "./fields";
import { keepLineEndings } from "./jsonText";
import { setFailed, withKey, type NewStepKind } from "./ops";
import styles from "./Editor.module.css";

const RETRIES = Array.from({ length: 11 }, (_, i) => i);

interface WorkflowFormProps {
  definition: WorkflowDefinition;
  apply: (next: WorkflowDefinition, key?: string | null) => void;
  onAddFirst: (kind: NewStepKind) => void;
}

/** What belongs to the whole workflow. */
export function WorkflowForm({ definition, apply, onAddFirst }: WorkflowFormProps) {
  const { t } = useTranslation("workflows");
  const retry = definition.defaults?.failed?.retry ?? 1;
  const then = definition.defaults?.failed?.then ?? ASK_OWNER_TARGET;
  const starts = Object.hasOwn(definition.steps, definition.start ?? "");
  return (
    <>
      <Field label={t("editor.name")}>
        {(id) => (
          <input
            id={id}
            className={styles.input}
            data-field="workflow.title"
            value={definition.title ?? ""}
            placeholder={readableName(definition.id)}
            onChange={(e) => apply(withKey(definition, "title", e.target.value || undefined), "title")}
          />
        )}
      </Field>
      <Field label={t("editor.description")}>
        {(id) => (
          <textarea
            id={id}
            rows={3}
            className={styles.input}
            data-field="workflow.description"
            value={definition.description ?? ""}
            onChange={(e) => {
              const next = keepLineEndings(definition.description ?? "", e.target.value);
              apply(withKey(definition, "description", next || undefined), "description");
            }}
          />
        )}
      </Field>
      <Field label={t("editor.starts_with")}>
        {(id) => (
          <select
            id={id}
            className={styles.input}
            data-field="workflow.start"
            value={starts ? `s:${definition.start}` : ""}
            onChange={(e) => e.target.value && apply({ ...definition, start: e.target.value.slice(2) })}
          >
            {!starts && <option value="">{t("editor.choose")}</option>}
            {Object.keys(definition.steps).map((step) => (
              <option key={step} value={`s:${step}`}>
                {labelOf(definition, step)}
              </option>
            ))}
          </select>
        )}
      </Field>
      <AddStep
        field="step.add.first"
        text={t("editor.add_first")}
        label={t("editor.add_first")}
        outcomes={[]}
        onAdd={onAddFirst}
      />
      <section className={styles.section}>
        <h3 className={styles.label}>{t("editor.failures")}</h3>
        <Field label={t("editor.retries")}>
          {(id) => (
            <select
              id={id}
              className={styles.input}
              data-field="workflow.retry"
              value={retry}
              onChange={(e) => apply(setFailed(definition, "retry", Number(e.target.value)))}
            >
              {!RETRIES.includes(retry) && <option value={retry}>{retry}</option>}
              {RETRIES.map((n) => (
                <option key={n} value={n}>
                  {t("editor.times", { count: n })}
                </option>
              ))}
            </select>
          )}
        </Field>
        <Field label={t("editor.then_on_failure")}>
          {(id) => (
            <TargetSelect
              id={id}
              definition={definition}
              field="workflow.failed"
              value={then}
              newEnds={false}
              onPick={(target) => {
                if (target === "ask_owner") apply(setFailed(definition, "then", ASK_OWNER_TARGET));
                else if (target && typeof target === "object") apply(setFailed(definition, "then", target.step));
              }}
            />
          )}
        </Field>
      </section>
      <p className={styles.hint}>{t("editor.in_json")}</p>
    </>
  );
}
