import { Lock } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import type { FactoryRun } from "../../../types/factory";
import styles from "./RecipeEditor.module.css";

/**
 * Whether a chat session has (or had) a review or merge-review run. The
 * backend caps every send into such a session at the `review` level whatever
 * the composer says (D31), so the composer shows that instead of a level it
 * would not get.
 */
export function isReviewSession(
  sessionId: string,
  runsByFactory: Record<string, FactoryRun[]>,
): boolean {
  for (const runs of Object.values(runsByFactory)) {
    for (const run of runs) {
      if (
        run.chat_session_id === sessionId &&
        (run.role_kind === "review" || run.role_kind === "merge_review")
      ) {
        return true;
      }
    }
  }
  return false;
}

/** A fixed "Review" level marker in the composer toolbar of a reviewer's session; nothing elsewhere. */
export function ReviewLevelPill({ sessionId }: { sessionId: string }) {
  const { t } = useTranslation("factoryRecipe");
  const review = useAppStore((s) => isReviewSession(sessionId, s.runsByFactory));
  if (!review) return null;
  return (
    <span className={styles.levelChip} data-testid="review-level" title={t("level_chip.tooltip")}>
      <Lock size={12} aria-hidden="true" />
      {t("level_chip.label")}
    </span>
  );
}
