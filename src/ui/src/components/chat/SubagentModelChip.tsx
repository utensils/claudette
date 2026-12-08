import { useTranslation } from "react-i18next";
import {
  isInheritedModel,
  modelFamily,
  subagentModelLabel,
} from "../../utils/subagentModel";
import { HighlightedPlainText } from "./HighlightedPlainText";
import type { SubagentModelInfo } from "./subagentRowModel";
import styles from "./SubagentRow.module.css";

/**
 * The model a subagent runs on. Solid when the model was chosen for the
 * agent (its call or its definition), dashed when inherited from the
 * parent; the tooltip names the source. Each family has a quiet swatch,
 * never coral (coral means running).
 */
export function SubagentModelChip({
  model,
  subagentType,
  searchQuery = "",
}: {
  model: SubagentModelInfo;
  subagentType?: string | null;
  searchQuery?: string;
}) {
  const { t } = useTranslation("chat");
  const label = subagentModelLabel(model.id);
  const source = model.source;
  const tooltip = source === "input"
    ? t("agent_model_source_input")
    : source === "definition"
      ? subagentType
        ? t("agent_model_source_definition", { type: subagentType })
        : t("agent_model_source_definition_default")
      : source === "parent"
        ? t("agent_model_source_parent")
        : source === "provider"
          ? t("agent_model_source_provider")
          : undefined;
  return (
    <span
      className={isInheritedModel(source) ? `${styles.modelChip} ${styles.modelChipInherited}` : styles.modelChip}
      data-family={modelFamily(model.id)}
      title={tooltip ? `${model.id} · ${tooltip}` : model.id}
    >
      <i className={styles.modelSwatch} aria-hidden="true" />
      {searchQuery ? <HighlightedPlainText text={label} query={searchQuery} /> : label}
    </span>
  );
}
