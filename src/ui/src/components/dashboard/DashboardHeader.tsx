import { useTranslation } from "react-i18next";
import { Button, Icon, Mascot, SegmentedControl } from "../ui";
import type { MascotPose } from "../ui";
import { useAppStore } from "../../stores/useAppStore";
import type { MetricsRange } from "../../types/metrics";
import { rangeLabelKey } from "./format";
import styles from "./DashboardView.module.css";

const RANGES: readonly MetricsRange[] = ["today", "7d", "30d"];

interface DashboardHeaderProps {
  runningCount: number;
  needYouCount: number;
  /** Omit to hide the button (the welcome card already holds the primary). */
  onNewWorkspace?: () => void;
  newWorkspaceDisabled?: boolean;
  /** Header mascot: working, done or idle (see dashboardMascotPose). */
  mascot?: MascotPose;
}

/**
 * Title, a live line ("3 agents running, 1 needs you."), the range
 * selector that drives the tiles and analytics, and the view's single
 * primary action.
 */
export function DashboardHeader({
  runningCount,
  needYouCount,
  onNewWorkspace,
  newWorkspaceDisabled,
  mascot = "idle",
}: DashboardHeaderProps) {
  const { t } = useTranslation("dashboard");
  const { t: tc } = useTranslation();
  const range = useAppStore((s) => s.dashboardRange);
  const setRange = useAppStore((s) => s.setDashboardRange);

  const running =
    runningCount > 0
      ? t("live_running", { count: runningCount })
      : t("live_none_running");
  const live =
    needYouCount > 0
      ? t("live_line", { running, needYou: t("live_need_you", { count: needYouCount }) })
      : t("live_line_running_only", { running });

  return (
    <header className={styles.header}>
      <div className={styles.headerLead}>
        <Mascot pose={mascot} size={48} />
        <div className={styles.headerText}>
          <h1 className={styles.title}>{tc("dashboard_title")}</h1>
          <p className={styles.liveLine} aria-live="polite">
            {live}
          </p>
        </div>
      </div>
      <div className={styles.headerActions}>
        <SegmentedControl
          aria-label={t("range_label")}
          size="sm"
          value={range}
          onChange={setRange}
          options={RANGES.map((r) => ({ value: r, label: t(rangeLabelKey(r)) }))}
        />
        {onNewWorkspace && (
          <Button
            variant="primary"
            icon={<Icon name="add" size={14} />}
            onClick={onNewWorkspace}
            disabled={newWorkspaceDisabled}
          >
            {t("new_workspace")}
          </Button>
        )}
      </div>
    </header>
  );
}
