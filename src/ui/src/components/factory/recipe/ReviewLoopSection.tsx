import { useState } from "react";
import { useTranslation } from "react-i18next";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { factoryErrorMessage } from "../../../utils/factoryError";
import type { Recipe, RecipeRole } from "../../../types/factory";
import type { Model } from "../../chat/modelRegistry";
import { Button, Switch } from "../../ui";
import { DescribeIt } from "./DescribeIt";
import { ReviewLoopEditor } from "./ReviewLoopEditor";
import { applyReviewSetup, claudetteReviewJson, defaultReviewLoop, type ReviewSetup } from "./recipeModel";
import styles from "./ReviewLoop.module.css";

interface ReviewLoopSectionProps {
  recipe: Recipe;
  /** The review role the setup lands on (the recipe's first). */
  role: RecipeRole;
  onChange: (next: Recipe) => void;
  registry: readonly Model[];
  repositoryId: string | null;
  /** Localized problems with the loop, and warnings that do not block saving. */
  errors: readonly string[];
  warnings: readonly string[];
}

/**
 * The review role's loop: the on/off switch, the loop controls, "Describe it"
 * and "Copy as .claudette.json". Every edit, typed or read from a sentence, is
 * folded into the draft by `applyReviewSetup`; nothing is saved here.
 */
export function ReviewLoopSection({
  recipe,
  role,
  onChange,
  registry,
  repositoryId,
  errors,
  warnings,
}: ReviewLoopSectionProps) {
  const { t } = useTranslation("factoryLoop");
  const [notice, setNotice] = useState<string | null>(null);
  const [copyError, setCopyError] = useState<string | null>(null);
  const loop = role.review_loop;
  const apply = (setup: ReviewSetup) => {
    setNotice(null);
    onChange(applyReviewSetup(recipe, setup));
  };

  const copy = async () => {
    const text = claudetteReviewJson(recipe);
    if (!text) return;
    setCopyError(null);
    try {
      await writeText(text);
      setNotice(t("copy.done"));
    } catch (err) {
      setCopyError(t("copy.failed", { message: factoryErrorMessage(err) }));
    }
  };

  return (
    <div className={styles.section} data-field="review.loop.section">
      <div className={styles.head}>
        <h4 className={styles.title}>{t("section.title")}</h4>
        <Switch
          checked={!!loop}
          label={t("switch.label")}
          onChange={(on) => apply({ review_loop: on ? defaultReviewLoop() : null })}
        />
      </div>
      <p className={styles.note}>{loop ? t("switch.on_hint") : t("switch.off_hint")}</p>
      {loop?.described_as && (
        <p className={styles.describedAs} data-field="review.loop.described">
          {t("described_as", { text: loop.described_as })}
        </p>
      )}
      <DescribeIt registry={registry} repositoryId={repositoryId} onApply={apply} />
      <ReviewLoopEditor
        value={loop ?? defaultReviewLoop()}
        disabled={!loop}
        field="review.loop"
        onChange={(next) => apply({ review_loop: next })}
      />
      {errors.map((m) => (
        <p key={m} className={styles.error} role="alert">
          {m}
        </p>
      ))}
      {warnings.map((m) => (
        <p key={m} className={styles.warn} role="status" data-field="review.loop.warning">
          {m}
        </p>
      ))}
      <div className={styles.actions}>
        <Button size="sm" data-field="review.copy" onClick={() => void copy()}>
          {t("copy.label")}
        </Button>
        <span className={styles.note}>{t("copy.hint")}</span>
      </div>
      {notice && (
        <p className={styles.note} role="status">
          {notice}
        </p>
      )}
      {copyError && (
        <p className={styles.error} role="alert">
          {copyError}
        </p>
      )}
    </div>
  );
}
