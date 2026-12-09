import { useTranslation } from "react-i18next";
import { cx } from "./cx";
import { isInheritedModel, modelFamily, modelLabel, type ModelSource } from "./modelName";
import styles from "./ModelChip.module.css";

export type { ModelSource } from "./modelName";

export interface ModelChipProps {
  /** The model id as the backend reports it (`claude-opus-5-5`, `gpt-5.5`). */
  model: string;
  /** Which rule chose it. `parent` draws the dashed, inherited look. */
  source?: ModelSource | null;
  /** Reasoning effort, shown after the name in mono (`high`). */
  effort?: string;
  className?: string;
}

const SOURCE_KEY = {
  input: "model_source_input",
  definition: "model_source_definition_default",
  parent: "model_source_parent",
  provider: "model_source_provider",
} as const satisfies Record<ModelSource, string>;

/**
 * The model an agent runs on: a family swatch, the name, an optional effort.
 * A touch screen has no tooltip, so the source is spoken by assistive tech as
 * hidden text instead of a `title`.
 */
export function ModelChip({ model, source, effort, className }: ModelChipProps) {
  const { t } = useTranslation("common");
  return (
    <span
      className={cx(styles.chip, isInheritedModel(source) && styles.inherited, className)}
      data-family={modelFamily(model)}
    >
      <i className={styles.swatch} aria-hidden="true" />
      {modelLabel(model)}
      {effort ? <span className={styles.effort}>{effort}</span> : null}
      {source ? <span className={styles.srOnly}>{`, ${t(SOURCE_KEY[source])}`}</span> : null}
    </span>
  );
}
