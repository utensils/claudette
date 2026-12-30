import { useTranslation } from "react-i18next";
import type { WorkflowDefinition } from "../../../types/workflowDefinitions";
import { Icon, Surface } from "../../ui";
import { describeStep, type WorkflowModel } from "../map";
import type { BotView } from "../page/pageModel";
import page from "../page/Workflows.module.css";
import type { NewStepKind, Way } from "./ops";
import { StepForm } from "./StepForm";
import { WorkflowForm } from "./WorkflowForm";
import styles from "./Editor.module.css";

interface EditorPanelProps {
  definition: WorkflowDefinition;
  model: WorkflowModel;
  /** The step being changed, or null for the whole workflow. */
  selected: string | null;
  /** What is wrong with what is being changed. */
  problems: readonly string[];
  locked: boolean;
  bots: BotView | null;
  apply: (next: WorkflowDefinition, key?: string | null) => void;
  onDelete: (id: string) => void;
  onAddOnWay: (way: Way, kind: NewStepKind) => void;
  onAddFirst: (kind: NewStepKind) => void;
}

/** The side panel: the selected step, or the workflow, to change. */
export function EditorPanel(props: EditorPanelProps) {
  const { definition, model, selected, apply } = props;
  const { t } = useTranslation("workflows");
  const { t: tMap } = useTranslation("workflowMap");
  const step = selected === null ? null : model.steps.get(selected);
  const described =
    selected !== null && step ? describeStep(tMap, model, { key: `s:${selected}`, step }) : null;
  return (
    <Surface as="aside" className={styles.panel} aria-label={t("editor.panel")} data-testid="step-editor">
      <div className={page.panelHead}>
        <span className={page.tile} aria-hidden="true">
          <Icon name={described?.icon ?? "workflow"} size={14} />
        </span>
        <h2 className={page.panelTitle} tabIndex={-1} data-field="panel.heading">
          {described?.title ?? t("editor.settings")}
        </h2>
      </div>
      {props.problems.map((text, i) => (
        <p key={i} className={styles.problem}>
          <Icon name="warning" size={14} />
          <span>{text}</span>
        </p>
      ))}
      <fieldset className={styles.field} disabled={props.locked}>
        {selected === null ? (
          <WorkflowForm definition={definition} apply={apply} onAddFirst={props.onAddFirst} />
        ) : (
          <StepForm
            key={selected}
            definition={definition}
            stepId={selected}
            bots={props.bots}
            apply={apply}
            onDelete={() => props.onDelete(selected)}
            onAddOnWay={props.onAddOnWay}
          />
        )}
      </fieldset>
    </Surface>
  );
}
