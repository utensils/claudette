import { useEffect, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { AgentStatus, Button, LoadingLabel } from "../../ui";
import { useAppStore } from "../../../stores/useAppStore";
import { OVERVIEW_PANEL_ID } from "../FactoryHeader";
import { FinishedPanel } from "./FinishedPanel";
import { LeadPanel } from "./LeadPanel";
import { NeedsYouPanel } from "./NeedsYouPanel";
import { OverviewTiles } from "./OverviewTiles";
import { UpNextPanel } from "./UpNextPanel";
import { WorkingNowPanel } from "./WorkingNowPanel";
import { pulseFor } from "./overviewModel";
import { useFactoryOverview, useNow } from "./useFactoryOverview";
import { useOverviewFormat } from "./useOverviewFormat";
import styles from "./FactoryOverview.module.css";

interface FactoryOverviewProps {
  factoryId: string;
}

/**
 * The factory's Overview tab, top to bottom: is it moving, what needs me,
 * who is working on what, what is the lead thinking, what is next and why
 * not yet, what got done. Reads `get_factory_overview` and re-reads when the
 * status snapshot changes (`factory-updated`) and every 30 s.
 */
export function FactoryOverview({ factoryId }: FactoryOverviewProps) {
  const { t: tt } = useTranslation("factoryOverview");
  const { t, msg, healthText } = useOverviewFormat();
  const tab = useAppStore((s) => s.factoryViewTab[factoryId] ?? "overview");
  const active = tab === "overview";
  const snapshot = useAppStore((s) => s.statusByFactory[factoryId]);
  const insights = useAppStore((s) => s.insightsByFactory[factoryId]);
  const setTab = useAppStore((s) => s.setFactoryViewTab);
  const { data, fetchedAt, error, refresh } = useFactoryOverview(factoryId, active);
  const now = useNow(active);

  // What the header and the board already load, plus the hourly spend for the sparkline.
  useEffect(() => {
    if (!active) return;
    const s = useAppStore.getState();
    if (!(factoryId in s.tasksByFactory)) void s.loadFactory(factoryId);
    void s.loadFactoryStatus(factoryId);
    void s.loadFactoryUsage(factoryId);
  }, [factoryId, active]);
  useEffect(() => {
    if (active) void useAppStore.getState().loadFactoryInsights(factoryId);
  }, [factoryId, active, fetchedAt]);

  const frame = (body: ReactNode) => (
    <div
      className={styles.pane}
      id={OVERVIEW_PANEL_ID}
      role="tabpanel"
      aria-labelledby="factory-tab-overview"
      data-factory-id={factoryId}
    >
      <h3 className={styles.srOnly}>{tt("title")}</h3>
      {body}
    </div>
  );

  if (!data) {
    return frame(
      error ? (
        <div className={styles.errorBox} role="alert">
          <span>{t("load_error", { message: error })}</span>
          <Button size="sm" onClick={() => void refresh()}>
            {t("retry")}
          </Button>
        </div>
      ) : (
        <LoadingLabel />
      ),
    );
  }

  const pulse = pulseFor(data);
  // The health line has no final stop and the clauses are sentences: a key composes them, so each locale punctuates its own way.
  const line = pulse.line ? healthText(data.health) : "";
  const extras = pulse.extras.map((p) => msg(p, { durations: p.durations })).join(" ");
  const sentence = line && extras ? t("health.with_extras", { line, extras }) : line || extras;

  return frame(
    <div className={styles.stack}>
      {error && (
        <div className={styles.errorBox} role="alert">
          <span>{t("load_error", { message: error })}</span>
          <Button size="sm" onClick={() => void refresh()}>
            {t("retry")}
          </Button>
        </div>
      )}
      <div className={styles.pulse} data-health={data.health.kind}>
        <AgentStatus state={pulse.state} size="2x" decorative />
        <div>
          <div className={styles.pulseTitle}>{msg(pulse.title)}</div>
          {sentence && <div className={styles.pulseSub}>{sentence}</div>}
        </div>
      </div>
      <OverviewTiles overview={data} spendByHour={insights?.spend_by_hour} />
      <div className={styles.twoCol}>
        <NeedsYouPanel
          factoryId={factoryId}
          overview={data}
          fetchedAt={fetchedAt}
          now={now}
          onChanged={() => void refresh()}
          onOpenTask={(taskId) => (taskId ? useAppStore.getState().openFactoryTask(factoryId, taskId) : setTab(factoryId, "board"))}
        />
        <LeadPanel factoryId={factoryId} overview={data} snapshot={snapshot} now={now} onChanged={() => void refresh()} />
      </div>
      <WorkingNowPanel
        factoryId={factoryId}
        overview={data}
        snapshot={snapshot}
        fetchedAt={fetchedAt}
        now={now}
        onChanged={() => void refresh()}
      />
      <div className={styles.twoCol}>
        <UpNextPanel factoryId={factoryId} overview={data} />
        <FinishedPanel factoryId={factoryId} overview={data} />
      </div>
    </div>,
  );
}
