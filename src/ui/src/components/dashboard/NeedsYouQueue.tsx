import { useTranslation } from "react-i18next";
import { AgentStatus, Button, Mascot, Surface } from "../ui";
import { useAppStore } from "../../stores/useAppStore";
import type { NeedsYouItem } from "./dashboardModel";
import styles from "./DashboardView.module.css";

interface NeedsYouQueueProps {
  items: readonly NeedsYouItem[];
  workspaceName: (id: string) => string;
  repoName: (workspaceId: string) => string;
}

/**
 * One row per pending question, approval and plan, each with one action
 * that opens the session where it's waiting. Hidden when nothing is.
 */
export function NeedsYouQueue({ items, workspaceName, repoName }: NeedsYouQueueProps) {
  const { t } = useTranslation("dashboard");
  const selectWorkspace = useAppStore((s) => s.selectWorkspace);
  const selectSession = useAppStore((s) => s.selectSession);

  if (items.length === 0) return null;

  const open = (item: NeedsYouItem) => {
    selectWorkspace(item.workspaceId);
    selectSession(item.workspaceId, item.sessionId);
  };

  return (
    <Surface as="section" level={2} className={styles.needsYou} aria-labelledby="dashboard-needs-you">
      <div className={styles.needsYouHeader}>
        <Mascot pose="needs-you" size={32} />
        <h2 id="dashboard-needs-you" className={styles.sectionTitle}>
          {t("needs_you_title")}
        </h2>
      </div>
      <ul className={styles.needsYouList}>
        {items.map((item) => {
          const name = workspaceName(item.workspaceId);
          const summary =
            item.summary ||
            (item.kind === "plan"
              ? t("needs_you_plan")
              : item.kind === "approval"
                ? t("needs_you_approval")
                : t("needs_you_question_fallback"));
          const isPlan = item.kind === "plan";
          return (
            <li key={`${item.kind}:${item.sessionId}`} className={styles.needsYouRow}>
              <AgentStatus state={isPlan ? "plan" : "needs-you"} />
              <div className={styles.needsYouBody}>
                <span className={styles.needsYouName}>
                  {name} <span className={styles.needsYouRepo}>{repoName(item.workspaceId)}</span>
                </span>
                <span className={styles.needsYouSummary}>{summary}</span>
              </div>
              <Button
                size="sm"
                onClick={() => open(item)}
                aria-label={
                  isPlan
                    ? t("needs_you_review_plan_aria", { name })
                    : t("needs_you_answer_aria", { name })
                }
              >
                {isPlan ? t("needs_you_review_plan") : t("needs_you_answer")}
              </Button>
            </li>
          );
        })}
      </ul>
    </Surface>
  );
}
