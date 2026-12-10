import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  FACTORIES_FEATURE,
  FACTORY_METHOD,
  localMidnight,
  toRpcError,
  useCan,
  useConnectionStatus,
  useSession,
  errorMessage,
  type FactoryOverview,
  type LaneRun,
  type NeedItem,
  type ReviewLoopAnswer,
  type ReviewRoundDetail,
} from "../../client";
import { BottomSheet, Card, Chip, IconButton, Meter, ModelChip, PillButton, PillRow, SectionHeader } from "../../design";
import { TextArea } from "../../components/TextArea";
import { ConnectionBanner } from "../../shell/ConnectionBanner";
import { PhaseNotice } from "../../shell/PhaseNotice";
import { screenPhase, useHostData } from "../../shell/useHostData";
import type { ActiveConnection } from "../../types";
import { money } from "./format";
import { budgetPercent, decisionFor, mayBeLoopAsk, shortDuration } from "./model";
import { RefreshFailed } from "./FactoryList";
import { NeedCard, type Outcome } from "./NeedCard";
import { useFactoryUpdates } from "./useFactoryUpdates";
import styles from "./Factories.module.css";

export interface FactoryViewProps {
  machine: ActiveConnection;
  factoryId: string;
  onBack: () => void;
  onPairAgain: () => void;
}

/** A factory's overview and, for each ask that is a review loop's, the round it asks about. */
interface Loaded {
  overview: FactoryOverview;
  /** Rounds by task id; `"failed"` for a task whose rounds could not be read. */
  rounds: Record<string, readonly ReviewRoundDetail[] | "failed">;
}

const STAGES = ["backlog", "in_flight", "in_review", "awaiting_approval", "done"] as const;

/**
 * One factory: task counts per stage, the budget, what waits on the owner
 * (with its buttons, for a role that may decide) and the runs in flight.
 * Reads and decides only: no pause, create or edit.
 */
export function FactoryView({ machine, factoryId, onBack, onPairAgain }: FactoryViewProps) {
  const { t } = useTranslation("factories");
  const { t: tShell } = useTranslation("shell");
  const id = machine.id;
  const session = useSession(id);
  const status = useConnectionStatus(id);
  const connected = status?.state === "connected";
  const canComplete = useCan(id, FACTORIES_FEATURE, FACTORY_METHOD.completeAction);
  const canAnswer = useCan(id, FACTORIES_FEATURE, FACTORY_METHOD.answerReviewLoop);

  const data = useHostData<Loaded>(
    id,
    async (s) => {
      const overview = await s.rpc.call(FACTORY_METHOD.overview, { factory_id: factoryId, since: localMidnight() });
      const rounds: Loaded["rounds"] = {};
      const tasks = new Set(overview.needs_you.filter(mayBeLoopAsk).map((n) => n.task_id as string));
      await Promise.all(
        [...tasks].map(async (taskId) => {
          try {
            rounds[taskId] = await s.rpc.call(FACTORY_METHOD.reviewRounds, { factory_id: factoryId, task_id: taskId });
          } catch {
            rounds[taskId] = "failed";
          }
        }),
      );
      return { overview, rounds };
    },
    { cache: `factory:${factoryId}` },
  );
  useFactoryUpdates(id, (touched) => {
    if (connected && (touched === "all" || touched.has(factoryId))) void data.refresh();
  });

  const [outcomes, setOutcomes] = useState<Record<number, Outcome>>({});
  // Said above the cards: the refetch that follows drops the card the outcome was on.
  const [alreadyDecided, setAlreadyDecided] = useState(false);
  const [replying, setReplying] = useState<NeedItem | null>(null);
  const [note, setNote] = useState("");
  // Taps arrive before React re-renders: a ref, not state, is what makes a double tap send once.
  const inFlight = useRef(new Set<number>());

  const decide = async (eventId: number, send: () => Promise<unknown>) => {
    if (inFlight.current.has(eventId)) return;
    inFlight.current.add(eventId);
    setAlreadyDecided(false);
    setOutcomes((o) => ({ ...o, [eventId]: { kind: "busy" } }));
    try {
      await send();
      setOutcomes((o) => ({ ...o, [eventId]: { kind: "done" } }));
      setReplying(null);
      void data.refresh();
    } catch (e) {
      if (toRpcError(e).kind === "already_decided") {
        setOutcomes((o) => ({ ...o, [eventId]: { kind: "already" } }));
        setAlreadyDecided(true);
        setReplying(null);
        void data.refresh();
      } else {
        setOutcomes((o) => ({ ...o, [eventId]: { kind: "failed", message: errorMessage(e) } }));
      }
    } finally {
      inFlight.current.delete(eventId);
    }
  };
  const complete = (eventId: number, text?: string) =>
    decide(eventId, () =>
      session.rpc.call(FACTORY_METHOD.completeAction, text === undefined ? { factory_id: factoryId, action_id: eventId } : { factory_id: factoryId, action_id: eventId, note: text }),
    );
  const answer = (taskId: string, askActionId: number, eventId: number, choice: ReviewLoopAnswer) =>
    decide(eventId, () => session.rpc.call(FACTORY_METHOD.answerReviewLoop, { factory_id: factoryId, task_id: taskId, answer: choice, ask_action_id: askActionId }));

  const phase = screenPhase({ gate: "supported", linkState: status?.state, hasData: data.data !== null, error: data.error });
  let body;
  if (phase === "content" && data.data) {
    const { overview, rounds } = data.data;
    body = (
      <>
        {data.error ? <RefreshFailed message={data.error} onRetry={() => void data.refresh()} /> : null}
        {alreadyDecided ? (
          <div role="status" className={styles.feedback}>
            <Chip variant="neutral">{t("already_decided")}</Chip>
            <span className={styles.meta}>{t("already_decided_body")}</span>
          </div>
        ) : null}
        <Stages overview={overview} />
        <Budget overview={overview} />
        <SectionHeader title={t("needs_you")} trailing={overview.needs_you.length > 0 ? String(overview.needs_you.length) : undefined} />
        {overview.needs_you.length === 0 ? (
          <p className={styles.meta}>{t("needs_you_empty")}</p>
        ) : (
          overview.needs_you.map((item, i) => {
            const decision = decisionFor(item, item.task_id !== null && mayBeLoopAsk(item) ? (rounds[item.task_id] ?? "failed") : null);
            const canDecide = decision.type === "loopAsk" ? canAnswer : canComplete;
            const eventId = item.event_id ?? -1;
            return (
              <NeedCard
                key={item.event_id ?? `${item.kind}-${i}`}
                item={item}
                decision={decision}
                canDecide={canDecide}
                outcome={outcomes[eventId]}
                onApprove={() => void complete(eventId)}
                onDone={() => void complete(eventId)}
                onReply={() => {
                  setNote("");
                  setReplying(item);
                }}
                onRetry={() => void data.refresh()}
                onAnswer={(choice) => {
                  if (decision.type === "loopAsk") void answer(decision.taskId, decision.askActionId, eventId, choice);
                }}
              />
            );
          })
        )}
        <SectionHeader title={t("in_flight")} trailing={t("workers", { busy: overview.workers_busy, max: overview.max_workers })} />
        <Runs runs={overview.lanes.flatMap((l) => (l.run ? [l.run] : []))} />
      </>
    );
  } else if (phase === "auth") {
    body = null;
  } else {
    body = (
      <PhaseNotice
        phase={phase === "content" ? "loading" : phase}
        machine={machine.name}
        feature={tShell("tab_factories")}
        error={data.error}
        onRetry={() => void data.refresh()}
        loadingTitle={t("loading_factory")}
      />
    );
  }

  const overview = data.data?.overview ?? null;
  const replyId = replying?.event_id ?? -1;
  const replyOutcome = outcomes[replyId];
  const replyBusy = replyOutcome?.kind === "busy";
  return (
    <>
      <ConnectionBanner connectionId={id} name={machine.name} onPairAgain={onPairAgain} updatedAt={data.fetchedAt} />
      <header className={styles.viewHead}>
        <IconButton icon="chevron-left" label={t("back")} onPress={onBack} />
        <div className={styles.viewTitle}>
          <h2 className={styles.factoryName}>{overview?.name ?? t("factory")}</h2>
          {overview ? <p className={styles.meta}>{t("factory_status", { status: t(`status_${overview.status}`, { defaultValue: overview.status }) })}</p> : null}
        </div>
      </header>
      {body}
      <BottomSheet open={replying !== null} onClose={() => setReplying(null)} label={t("reply_title")}>
        <div className={styles.sheet}>
          <h3 className={styles.needTitle}>{t("reply_title")}</h3>
          <p className={styles.needBody}>{replying?.summary}</p>
          <TextArea label={t("reply_label")} value={note} onChange={setNote} placeholder={t("reply_placeholder")} disabled={replyBusy} />
          {replyOutcome?.kind === "failed" ? (
            <div role="alert" className={styles.feedback}>
              <Chip variant="bad" icon="warning">
                {t("not_sent")}
              </Chip>
              <span className={styles.meta}>{replyOutcome.message}</span>
            </div>
          ) : null}
          <PillRow>
            <PillButton variant="ghost" label={t("cancel")} disabled={replyBusy} onPress={() => setReplying(null)} />
            <PillButton variant="primary" label={t("send_reply")} disabled={replyBusy || note.trim() === "" || replyId < 0} onPress={() => void complete(replyId, note.trim())} />
          </PillRow>
        </div>
      </BottomSheet>
    </>
  );
}

function Stages({ overview }: { overview: FactoryOverview }) {
  const { t } = useTranslation("factories");
  const counts = overview.stage_counts;
  // A desktop before #1247 sends no counts: leave them out rather than show zeros.
  if (!counts) return null;
  return (
    <dl className={styles.stages} aria-label={t("stages")}>
      {STAGES.map((stage) => (
        <div key={stage} className={styles.stage}>
          <dt className={styles.stageLabel}>{t(`stage_${stage}`)}</dt>
          <dd className={styles.stageCount}>{counts[stage]}</dd>
        </div>
      ))}
    </dl>
  );
}

function Budget({ overview }: { overview: FactoryOverview }) {
  const { t } = useTranslation("factories");
  const { spent_usd: spent, budget_usd: budget, over_budget: over } = overview.spend;
  const percent = budgetPercent(spent, budget);
  const text = budget === null ? t("spend_no_budget", { spent: money(spent) }) : t("spend_of_budget", { spent: money(spent), budget: money(budget) });
  return (
    <Card as="section">
      <div className={styles.budget}>
        <div className={styles.budgetHead}>
          <span className={styles.meta}>{t("budget")}</span>
          <span className={styles.amount}>{text}</span>
        </div>
        {percent !== null ? <Meter value={percent} label={t("budget_meter")} valueText={text} /> : null}
        {over ? (
          <div>
            <Chip variant="bad" icon="warning">
              {t("over_budget")}
            </Chip>
          </div>
        ) : null}
      </div>
    </Card>
  );
}

function Runs({ runs }: { runs: LaneRun[] }) {
  const { t } = useTranslation("factories");
  const { t: tShell } = useTranslation("shell");
  if (runs.length === 0) return <p className={styles.meta}>{t("in_flight_empty")}</p>;
  return (
    <ul className={styles.runs} aria-label={t("in_flight")}>
      {runs.map((run) => (
        <li key={run.run_id} className={styles.run}>
          <div className={styles.runText}>
            <span className={styles.runTitle}>{run.task_title ?? run.role_label}</span>
            <span className={styles.runLine}>
              <span className={styles.meta}>{run.role_label}</span>
              {run.model ? <ModelChip model={run.model} /> : <span className={styles.meta}>{t("default_model")}</span>}
              {run.status !== "running" ? <Chip variant={run.status === "needs_attention" ? "warn" : "neutral"}>{t(`run_${run.status}`, { defaultValue: run.status })}</Chip> : null}
            </span>
          </div>
          <span className={styles.amount}>{shortDuration(tShell, run.age_seconds)}</span>
        </li>
      ))}
    </ul>
  );
}
