import { useTranslation } from "react-i18next";
import type {
  ConflictResolution,
  RecipeTemplateImportPreview,
} from "../../../types/bundle";
import { revealHidden } from "../../../utils/revealInvisible";
import { SegmentedControl } from "../../ui";
import styles from "./BundleModals.module.css";

export type DefaultRecipeAnswer = "keep" | "change";

/** The template this import could make the recipe of new factories, if any. */
export function defaultRecipeCandidate(
  templates: RecipeTemplateImportPreview[],
  policy: ConflictResolution,
): RecipeTemplateImportPreview | undefined {
  return templates.find(
    (tpl) =>
      tpl.default_change === "becomes_default" ||
      (tpl.default_change === "replaces_default" && policy === "overwrite"),
  );
}

/** Says what the import does to the recipe new factories start from, and asks. */
export function DefaultRecipeChoice({
  template,
  answer,
  onAnswer,
}: {
  template: RecipeTemplateImportPreview;
  answer: DefaultRecipeAnswer | null;
  onAnswer: (answer: DefaultRecipeAnswer) => void;
}) {
  const { t } = useTranslation("settings");
  const kind = template.default_change === "replaces_default" ? "replaces" : "becomes";
  return (
    <div className={styles.group} data-testid="bundle-default-recipe">
      <p id="bundle-default-recipe-text">
        {t(`bundle_default_${kind}`, { name: revealHidden(template.name) })}
      </p>
      <SegmentedControl<DefaultRecipeAnswer | "">
        aria-labelledby="bundle-default-recipe-text"
        value={answer ?? ""}
        onChange={(value) => value && onAnswer(value)}
        options={[
          { value: "keep", label: t(`bundle_default_${kind}_keep`) },
          { value: "change", label: t(`bundle_default_${kind}_change`) },
        ]}
      />
    </div>
  );
}
