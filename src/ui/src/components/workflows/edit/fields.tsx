// Small labelled controls shared by the step and workflow forms.
import { useId, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { WorkflowDefinition } from "../../../types/workflowDefinitions";
import { revealHidden } from "../../../utils/revealInvisible";
import { ASK_OWNER, nameOf } from "../map";
import type { Target } from "./ops";
import styles from "./Editor.module.css";

/** A label above one control, which gets the id to carry. */
export function Field({ label, hint, children }: { label: string; hint?: string; children: (id: string) => ReactNode }) {
  const id = useId();
  return (
    <div className={styles.field}>
      <label className={styles.label} htmlFor={id}>
        {label}
      </label>
      {children(id)}
      {hint && <p className={styles.hint}>{hint}</p>}
    </div>
  );
}

/** What to call a step in a list of choices. */
export function labelOf(def: WorkflowDefinition, id: string): string {
  const title = Object.hasOwn(def.steps, id) ? def.steps[id].title : null;
  return title ? revealHidden(title) : nameOf(id);
}

interface TargetSelectProps {
  id?: string;
  label?: string;
  definition: WorkflowDefinition;
  /** As written; undefined when nothing is. */
  value: string | null | undefined;
  /** Says what happens with nothing written, and lets that be chosen. */
  unset?: string;
  /** Whether a new end may be made here. */
  newEnds?: boolean;
  onPick: (target: Target | null) => void;
  field?: string;
}

/** Where a result goes: a step, you, or an end. */
export function TargetSelect(props: TargetSelectProps) {
  const { definition, value, unset, newEnds = true, onPick } = props;
  const { t } = useTranslation("workflows");
  const missing = !!value && value !== ASK_OWNER && !Object.hasOwn(definition.steps, value);
  const selected = !value ? "" : value === ASK_OWNER ? "ask" : `s:${value}`;
  return (
    <select
      id={props.id}
      aria-label={props.label}
      className={styles.input}
      data-field={props.field}
      value={selected}
      onChange={(e) => {
        const v = e.target.value;
        if (v === "") onPick(null);
        else if (v === "ask") onPick("ask_owner");
        else if (v === "new_done" || v === "new_stop") onPick(v);
        else onPick({ step: v.slice(2) });
      }}
    >
      {(unset !== undefined || !value) && <option value="">{unset ?? t("editor.choose")}</option>}
      {missing && <option value={selected}>{t("panel.missing_step", { step: revealHidden(value) })}</option>}
      {Object.keys(definition.steps).map((id) => (
        <option key={id} value={`s:${id}`}>
          {labelOf(definition, id)}
        </option>
      ))}
      <option value="ask">{t("panel.asks_you")}</option>
      {newEnds && (
        <>
          <option value="new_done">{t("editor.new_done")}</option>
          <option value="new_stop">{t("editor.new_stop")}</option>
        </>
      )}
    </select>
  );
}
