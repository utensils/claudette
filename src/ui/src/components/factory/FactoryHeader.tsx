import { useRef, useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore, type AppState } from "../../stores/useAppStore";
import { AgentStatus, Icon } from "../ui";
import { FACTORY_VIEW_TABS, type FactoryViewTab } from "../../stores/slices/factorySlice";
import { completeFactory, openUrl, pauseFactory, resumeFactory } from "../../services/tauri";
import { factoryErrorMessage } from "../../utils/factoryError";
import type { Factory } from "../../types/factory";
import { SPAWN_BLOCK_KEYS, doneTasks, formatUsd, spendFigure, totalTasks } from "./factoryModel";
import { formatDuration } from "./shared/duration";
import { leadAgentGlyph, leadLine, overviewLeadState } from "./overview/overviewModel";
import { useFactoryOverview } from "./overview/useFactoryOverview";
import { BudgetHeldNote } from "./BudgetHeldNote";
import { RecipeDrawerButton } from "./recipe/RecipeDrawerButton";
import { RightSidebarToggle } from "../shared/PanelToggles";
import styles from "./FactoryView.module.css";

export const OVERVIEW_PANEL_ID = "factory-overview-panel";
export const BOARD_PANEL_ID = "factory-board-panel";
export const TRACKS_PANEL_ID = "factory-tracks-panel";
export const DASHBOARD_PANEL_ID = "factory-dashboard-panel";

const TABS: readonly FactoryViewTab[] = FACTORY_VIEW_TABS;

/** The tab panel each tab controls; the lead chat has no panel id of its own. */
const PANEL_IDS: Partial<Record<FactoryViewTab, string>> = {
  overview: OVERVIEW_PANEL_ID,
  board: BOARD_PANEL_ID,
  tracks: TRACKS_PANEL_ID,
  dashboard: DASHBOARD_PANEL_ID,
};

interface FactoryHeaderProps {
  factory: Factory;
  tab: FactoryViewTab;
  onTab: (tab: FactoryViewTab) => void;
}

/**
 * Header of a factory's lead workspace: name, status, the numbers an owner
 * checks (agents, tasks, spend, capacity), pause and resume, and the Board /
 * Tracks / Dashboard / Lead chat tabs.
 */
export function FactoryHeader({ factory, tab, onTab }: FactoryHeaderProps) {
  const { t, i18n } = useTranslation("factory");
  const { t: tStart } = useTranslation("factoryStart");
  const { t: tOv } = useTranslation("factoryOverview");
  const snapshot = useAppStore((s: AppState) => s.statusByFactory[factory.id]);
  const usage = useAppStore((s: AppState) => s.usageByFactory[factory.id]);
  const [pending, setPending] = useState(false);
  const [confirmingFactoryId, setConfirmingFactoryId] = useState<string | null>(null);
  const [errorState, setErrorState] = useState<{ factoryId: string; message: string } | null>(null);
  const error = errorState?.factoryId === factory.id ? errorState.message : null;

  const status = snapshot?.status ?? factory.status;
  const spend = snapshot?.spend;
  const deliveryMode = snapshot?.delivery_mode ?? factory.delivery_mode ?? "per_task_pr";
  const integrationBranch = snapshot?.integration_branch ?? factory.integration_branch ?? null;
  const prNumber = snapshot?.pr_number ?? factory.pr_number ?? null;
  const prUrl = snapshot?.pr_url ?? factory.pr_url ?? null;
  // The lead is counted apart from the workers; whether it is mid-turn comes from the overview.
  const overview = useFactoryOverview(factory.id).data;
  const lead = snapshot ? leadLine(snapshot, overview ? overviewLeadState(overview) : null) : null;

  // A draft saved from the setup sheet: paused, never started. Only that
  // state offers "Start"; the action is `resume_factory` either way.
  const isDraft = status === "paused" && snapshot?.never_started === true;
  const canEnd = status === "active" || status === "paused";
  const hasActiveRuns = snapshot?.active_runs.some((r) => r.role_kind !== "lead") ?? false;
  const confirmingComplete = confirmingFactoryId === factory.id && canEnd && !hasActiveRuns;

  // Set synchronously, so a double click cannot send a second mutation before
  // the disabled button has rendered.
  const inFlight = useRef(false);
  const runAction = async (work: () => Promise<unknown>) => {
    if (inFlight.current) return;
    inFlight.current = true;
    setPending(true);
    setErrorState(null);
    setConfirmingFactoryId(null);
    try {
      await work();
      await useAppStore.getState().handleFactoryUpdated({ factory_id: factory.id });
    } catch (err) {
      setErrorState({ factoryId: factory.id, message: factoryErrorMessage(err) });
    } finally {
      inFlight.current = false;
      setPending(false);
    }
  };

  const toggle = () => runAction(() => (status === "paused" ? resumeFactory : pauseFactory)(factory.id));
  const complete = () => runAction(() => completeFactory(factory.id));

  const onTabKey = (e: KeyboardEvent<HTMLButtonElement>) => {
    if (e.key !== "ArrowRight" && e.key !== "ArrowLeft") return;
    e.preventDefault();
    const step = e.key === "ArrowRight" ? 1 : -1;
    const next = TABS[(TABS.indexOf(tab) + step + TABS.length) % TABS.length];
    onTab(next);
    const tablist = e.currentTarget.parentElement;
    queueMicrotask(() =>
      tablist?.querySelector<HTMLButtonElement>(`[data-tab="${next}"]`)?.focus(),
    );
  };

  let spendText: string | null = null;
  if (snapshot) {
    const figure = spendFigure(snapshot, usage, overview?.spend.spent_usd);
    spendText =
      figure.kind === "none"
        ? t("header.spend_none")
        : figure.estimated
          ? t("header.spend_estimated", { amount: formatUsd(figure.usd, i18n.language) })
          : formatUsd(figure.usd, i18n.language);
  }

  let leadText = "";
  if (snapshot && lead) {
    leadText =
      lead === "silent"
        ? snapshot.lead_stall
          ? tOv("header.lead_silent", { duration: formatDuration(snapshot.lead_stall.seconds * 1000, t, i18n.language) })
          : tOv("header.lead_silent_unknown")
        : tOv(`header.lead_${lead}`);
  }
  const budget = snapshot?.spend.budget_usd ?? null;
  const spendLine =
    spendText !== null && budget !== null
      ? tOv("header.spend_of", { spent: spendText, budget: formatUsd(budget, i18n.language) })
      : spendText;

  return (
    <header className={styles.header}>
      <div className={styles.headerTop}>
        <h2 className={styles.factoryName} title={factory.name}>
          {factory.name}
        </h2>
        <span className={`${styles.statusPill} ${styles[`statusPill_${status}`] ?? ""}`}>
          {t(`status.${status}`)}
        </span>
        {deliveryMode === "integration_branch" && integrationBranch && (
          <span
            className={styles.branchPill}
            title={t("header.integration_branch_title", { branch: integrationBranch })}
            data-testid="integration-branch-pill"
          >
            <Icon name="branch" size={14} />
            <span className={styles.branchName}>{integrationBranch}</span>
          </span>
        )}
        {deliveryMode === "integration_branch" && prUrl && (
          <button
            type="button"
            className={styles.prPill}
            onClick={() => void openUrl(prUrl).catch(() => {})}
            title={prUrl}
            aria-label={
              prNumber != null
                ? t("header.open_pr_number_aria", { number: prNumber })
                : t("header.open_pr_aria")
            }
            data-testid="integration-pr-link"
          >
            <Icon name="pull-request" size={14} />
            <span>{prNumber != null ? t("card.pr", { number: prNumber }) : t("header.open_pr")}</span>
          </button>
        )}
        {deliveryMode === "integration_branch" && !prUrl && prNumber != null && (
          <span className={styles.branchPill} data-testid="integration-pr-badge">
            <Icon name="pull-request" size={14} />
            <span>{t("card.pr", { number: prNumber })}</span>
          </span>
        )}
        <div className={styles.headerActions}>
          {canEnd && (
            <>
              <button type="button" className={styles.btn} onClick={toggle} disabled={pending}>
                {isDraft ? tStart("header.start") : status === "paused" ? t("header.resume") : t("header.pause")}
              </button>
              {confirmingComplete ? (
                <span className={styles.confirm} role="group" aria-label={t("header.complete_confirm")}>
                  <span>{t("header.complete_confirm")}</span>
                  <button
                    type="button"
                    className={`${styles.btn} ${styles.btnPrimary}`}
                    onClick={complete}
                    disabled={pending}
                    data-testid="factory-complete-confirm"
                  >
                    {t("header.complete_yes")}
                  </button>
                  <button
                    type="button"
                    className={styles.btn}
                    onClick={() => setConfirmingFactoryId(null)}
                    disabled={pending}
                  >
                    {t("common.cancel")}
                  </button>
                </span>
              ) : (
                <button
                  type="button"
                  className={styles.btn}
                  onClick={() => {
                    setErrorState(null);
                    setConfirmingFactoryId(factory.id);
                  }}
                  disabled={pending || hasActiveRuns}
                  title={hasActiveRuns ? t("header.complete_active_runs") : undefined}
                  data-testid="factory-complete-btn"
                >
                  {t("header.complete")}
                </button>
              )}
            </>
          )}
          <button
            type="button"
            className={styles.btn}
            data-testid="factory-export-btn"
            onClick={() =>
              useAppStore
                .getState()
                .openModal("exportBundle", { selection: { factory_ids: [factory.id] } })
            }
          >
            {t("header.export", "Export")}
          </button>
          <RecipeDrawerButton key={factory.id} factory={factory} />
          <RightSidebarToggle />
        </div>
      </div>
      {snapshot && spend && (
        <ul className={styles.stats} aria-label={t("header.stats_aria")}>
          <li className={styles.stat} data-stat="agents">
            <AgentStatus state={spend.active_workers > 0 ? "running" : "idle"} decorative />{" "}
            <strong>{tOv("header.workers_busy", { busy: spend.active_workers, max: spend.max_workers })}</strong>
          </li>
          {lead && (
            <li className={styles.stat} data-stat="lead">
              {tOv("header.lead")} <AgentStatus state={leadAgentGlyph(lead)} decorative />{" "}
              <strong>{leadText}</strong>
            </li>
          )}
          <li className={styles.stat} data-stat="done">
            <strong>{tOv("header.done", { done: doneTasks(snapshot), total: totalTasks(snapshot) })}</strong>
          </li>
          <li className={styles.stat} data-stat="spend">
            <strong>{spendLine}</strong>
          </li>
        </ul>
      )}
      <BudgetHeldNote snapshot={snapshot} where="header" />
      {spend?.blocked_by && !(snapshot?.budget_wakes_held && spend.blocked_by === "over_budget") && (
        <p className={styles.blockedNote} role="status">
          {t(`blocked.${SPAWN_BLOCK_KEYS[spend.blocked_by]}`, { status: t(`status.${spend.status}`) })}
        </p>
      )}
      {status === "paused" && snapshot?.pause_reason === "starter_removed" && (
        <p className={styles.blockedNote} role="status" data-testid="paused-starter-removed">
          {t("header.paused_starter_removed")}
        </p>
      )}
      {snapshot?.lead_wakes_held && (
        <p className={styles.blockedNote} role="status" data-testid="wakes-held">
          {t("header.wakes_held")}
        </p>
      )}
      {error && (
        <p className={styles.inlineError} role="alert">
          {error}
        </p>
      )}
      <div className={styles.tabs} role="tablist" aria-label={t("tabs.aria")}>
        {TABS.map((id) => (
          <button
            key={id}
            type="button"
            role="tab"
            data-tab={id}
            id={`factory-tab-${id}`}
            aria-selected={tab === id}
            aria-controls={PANEL_IDS[id]}
            tabIndex={tab === id ? 0 : -1}
            className={styles.tab}
            onClick={() => onTab(id)}
            onKeyDown={onTabKey}
          >
            {t(`tabs.${id}`)}
          </button>
        ))}
      </div>
    </header>
  );
}
