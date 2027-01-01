import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useShallow } from "zustand/react/shallow";
import { stopWorkflowRun } from "../../../services/tauri/workflowRuns";
import { useAppStore } from "../../../stores/useAppStore";
import type { WorkflowRunDetail, WorkflowRunQuestion } from "../../../types/workflowRuns";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { formatElapsedCompact } from "../../../utils/format";
import { revealHidden } from "../../../utils/revealInvisible";
import { sessionAsks } from "../../chat/bots/botRunModel";
import { PanelHeader } from "../../shared/PanelHeader";
import { AgentStatus, Button, Icon, LoadingLabel, Surface } from "../../ui";
import { readWorkflow, WorkflowMap, type LineInfo, type StepDecoration } from "../map";
import { useBesideMap } from "../page/useBesideMap";
import {
  agentName,
  agentsOfVisit,
  answeredWord,
  definitionOf,
  draftKey,
  exitOf,
  lineKey,
  roundText,
  secondsBetween,
  stepTitle,
  takenLines,
  visitStatus,
  visitText,
} from "./runModel";
import { PullRequestButton } from "./PullRequestButton";
import { progressText } from "./pullRequestText";
import { RunQuestion } from "./RunQuestion";
import { openRunChat } from "./runLinks";
import { RUN_PHASE_GLYPH } from "./runStateText";
import { statusLine } from "./statusLine";
import { useRun } from "./useRun";
import { StatusMark, VisitEntry } from "./VisitEntry";
import pageStyles from "../page/Workflows.module.css";
import styles from "./Run.module.css";

const PANEL_WIDTH = 300;
/** How often the times move on. */
export const TICK_MS = 10_000;

/** The page of one run. Mount per run. */
export function WorkflowRunPage({ runId }: { runId: string }) {
  const { t } = useTranslation("workflowRun");
  const { t: tw } = useTranslation("workflows");
  const { run, error, deaf, apply, reload } = useRun(runId);
  const leave = useAppStore((s) => s.leaveWorkflowRun);
  const fromPage = useAppStore((s) => s.workflowsRunFromPage);
  const workspaceName = useAppStore((s) => s.workspaces.find((w) => w.id === run?.workspace_id)?.name);
  const back = (
    <button type="button" className={pageStyles.back} data-field="back" onClick={leave}>
      <Icon name="chevron-left" size={14} />
      {!fromPage && workspaceName ? revealHidden(workspaceName) : tw("title")}
    </button>
  );
  return (
    <div className={pageStyles.frame} data-testid="workflow-run">
      <PanelHeader left={<span className={pageStyles.headerTitle}>{tw("title")}</span>} />
      {run ? (
        <RunView run={run} error={error} deaf={deaf} apply={apply} reload={reload} back={back} />
      ) : (
        <div className={pageStyles.page}>
          <div>{back}</div>
          {error ? (
            <div className={pageStyles.errorRow}>
              <span role="alert" className={pageStyles.error}>
                {t("load_failed", { message: error })}
              </span>
              <Button size="sm" onClick={reload}>
                {tw("reload")}
              </Button>
            </div>
          ) : (
            <LoadingLabel />
          )}
        </div>
      )}
    </div>
  );
}

function useNow(running: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!running) return;
    const timer = setInterval(() => setNow(Date.now()), TICK_MS);
    return () => clearInterval(timer);
  }, [running]);
  return now;
}

/** What a run that waits for its turn waits for. */
function useWaitingFor(run: WorkflowRunDetail): string {
  const { t } = useTranslation("chat");
  const [, kind, session] = /^(\w+):(.*)$/s.exec(run.waiting_for ?? "") ?? [];
  const name = useAppStore(
    (s) => s.sessionsByWorkspace[run.workspace_id]?.find((x) => x.id === session)?.name ?? null,
  );
  const holder = useAppStore((s) => s.workspaceEditors[run.workspace_id]?.kind);
  const here = session === run.origin_session_id;
  if (kind === "chat" && here) return t("bot_waits_this_chat");
  if (kind === "chat" && name) return t("bot_waits_chat", { name });
  if (kind === "bot" && name) return t("bot_waits_bot", { name });
  if (kind === "remote_control" && here) return t("bot_waits_remote_control_here");
  if (kind === "remote_control" && name) return t("bot_waits_remote_control", { name });
  // These have the turn without a chat of their own.
  if (kind === "bot" && !session && holder === "command") return t("bot_waits_command");
  if (kind === "bot" && !session && holder === "pull_request") return t("bot_waits_pull_request");
  return t("bot_waits_workspace");
}

interface RunViewProps {
  run: WorkflowRunDetail;
  error: string | null;
  deaf: boolean;
  apply: (run: WorkflowRunDetail) => void;
  reload: () => void;
  back: React.ReactNode;
}

function RunView({ run, error, deaf, apply, reload, back }: RunViewProps) {
  const { t } = useTranslation("workflowRun");
  const { t: tw } = useTranslation("workflows");
  const { t: tc } = useTranslation("common");
  const words = useMemo(() => ({ t, tw }), [t, tw]);
  const over = run.ended_at !== null;
  const now = useNow(!over);
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => heading.current?.focus(), []);

  // The run keeps its own copy, which never changes: read once per run, so the
  // map is not laid out again on every update.
  const hasWorkflow = run.workflow !== null;
  const definition = useMemo(
    () => definitionOf(tw, run),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [tw, hasWorkflow],
  );
  const model = useMemo(() => readWorkflow(definition), [definition]);

  const workspace = useAppStore((s) => s.workspaces.find((w) => w.id === run.workspace_id));
  const live = workspace?.status === "Active";
  const chat = run.origin_session_id;
  const chatThere = useAppStore((s) => {
    const sessions = s.sessionsByWorkspace[run.workspace_id];
    return chat !== null && (!sessions || sessions.some((x) => x.id === chat && x.status === "Active"));
  });
  const nameOf = useCallback(
    (handle: string) => {
      const agent = run.agents.find((a) => a.bot === handle);
      return agent ? agentName(agent) : revealHidden(handle);
    },
    [run.agents],
  );
  const current = run.history[run.history.length - 1];
  const atWork = !over && current ? agentsOfVisit(run.agents, current.visit).filter((a) => a.finished_at === null) : [];
  const askingIds = useAppStore(
    useShallow((s) =>
      atWork.flatMap((a) =>
        a.chat_session_id && sessionAsks(s, run.workspace_id, a.chat_session_id) ? [a.chat_session_id] : [],
      ),
    ),
  );
  const asker = atWork.find((a) => a.chat_session_id === askingIds[0]);
  const waitingFor = useWaitingFor(run);
  const status = statusLine(words, run, definition, {
    sleeping: workspace?.sleeping ?? false,
    asking: asker ? agentName(asker) : null,
    waitingFor,
    nameOf,
  });
  const elapsed = secondsBetween(run.created_at, run.ended_at, now);

  // A question that leaves the screen without this page having answered it was
  // answered, or withdrawn, somewhere else.
  const [seen, setSeen] = useState<WorkflowRunQuestion | null>(run.question);
  // In flight, and then for good once it was this page that closed it.
  const [sending, setSending] = useState<string | null>(null);
  const [own, setOwn] = useState<ReadonlySet<string>>(() => new Set());
  const settle = useCallback((actionId: string, mine: boolean) => {
    setSending(null);
    if (mine) setOwn((known) => new Set(known).add(actionId));
  }, []);
  const [closed, setClosed] = useState<string | null>(null);
  if ((run.question?.action_id ?? null) !== (seen?.action_id ?? null)) {
    setSeen(run.question);
    if (seen) setClosed(seen.action_id);
  }
  const elsewhere = closed !== null && closed !== sending && !own.has(closed) ? closed : null;
  const closedAnswer = elsewhere ? run.answers.find((a) => a.action_id === elsewhere) : undefined;
  const unsent = useAppStore((s) => (elsewhere ? s.workflowsRunDrafts[draftKey(run.id, elsewhere)]?.text : undefined));
  // The buttons the focus was on are gone.
  useEffect(() => {
    if (closed !== null && document.activeElement === document.body) heading.current?.focus();
  }, [closed]);

  const [confirming, setConfirming] = useState(false);
  const [stopping, setStopping] = useState(false);
  const [stopError, setStopError] = useState<string | null>(null);
  const keep = useRef<HTMLButtonElement>(null);
  const stopButton = useRef<HTMLButtonElement>(null);
  const wasConfirming = useRef(false);
  useEffect(() => {
    if (confirming) keep.current?.focus();
    else if (wasConfirming.current) stopButton.current?.focus();
    wasConfirming.current = confirming;
  }, [confirming]);
  const stop = async () => {
    setStopping(true);
    setStopError(null);
    // The question goes away because of the owner's own Stop.
    const asked = run.question?.action_id ?? null;
    setSending(asked);
    try {
      apply(await stopWorkflowRun(run.id));
      if (asked !== null) settle(asked, true);
      // The Stop button leaves with the run's end, so focus does not go back.
      wasConfirming.current = false;
      setConfirming(false);
      heading.current?.focus();
    } catch (err) {
      if (asked !== null) settle(asked, false);
      setStopError(t("stop_failed", { message: factoryErrorMessage(err) }));
    } finally {
      setStopping(false);
    }
  };

  const [selected, setSelected] = useState<string | null>(null);
  const taken = useMemo(() => takenLines(definition, run.history), [definition, run.history]);
  const lineTone = (line: LineInfo) => {
    if (!taken.has(lineKey(line.from, line.to))) return "idle" as const;
    const into = current && (current.kind === "ask_owner" ? null : current.step);
    return !over && current?.status === "running" && line.to === into ? ("running" as const) : ("done" as const);
  };

  const decorate = (id: string): StepDecoration | undefined => {
    const state = run.steps.find((s) => s.step === id);
    const step = model.steps.get(id);
    if (!state || !step) return undefined;
    // A result is marked as taken by its own line only; a run sent elsewhere
    // marks the round limit's, where that is where it went.
    const exits = run.history.flatMap((v) => {
      const exit = v.step === id ? exitOf(definition, v) : null;
      return exit ? [{ ...exit, outcome: v.outcome }] : [];
    });
    const takenLeads = step.routes.flatMap((route, i) =>
      exits.some((e) =>
        e.next === route.to && (route.outcome === null ? !e.byOutcome : e.byOutcome && e.outcome === route.outcome),
      )
        ? [i]
        : [],
    );
    const last = [...run.history].reverse().find((v) => v.step === id);
    const shownAs = last && state.status === "done" ? visitStatus(definition, last) : state.status;
    const round = roundText(t, state);
    let detail = t("step.not_reached");
    if (state.status === "running") {
      const working = last?.pull_request
        ? progressText(words, last.pull_request)
        : t(step.kind === "command" ? "command.running" : "step.running");
      detail = [run.waiting_for === null ? working : t("phase.waiting"), round].filter(Boolean).join(" · ");
    } else if (state.status === "needs_owner") {
      detail = t("step.needs_owner");
    } else if (last && state.status !== "not_reached") {
      detail = [visitText(words, run, definition, last), round].filter(Boolean).join(" · ");
    }
    const tone = (
      { not_reached: "upcoming", running: "running", needs_owner: "waiting", done: "done", problem: "problem" } as const
    )[shownAs as "done"];
    return {
      tone,
      detail,
      takenLeads,
      badge: shownAs === "not_reached" ? undefined : <StatusMark status={shownAs} />,
    };
  };

  const { split, beside, mapStyle, setMapWidth } = useBesideMap(PANEL_WIDTH);
  const picked = selected !== null && model.steps.has(selected) ? selected : null;
  const visitsOfPicked = picked === null ? [] : run.history.filter((v) => v.step === picked);
  const title = definition?.title || run.workflow?.id || t("untitled");
  // The words the chat sent along with the start.
  const request = run.message?.trim();

  return (
    <div className={pageStyles.scroll}>
      <div className={pageStyles.page}>
        <header className={pageStyles.header}>
          <div className={pageStyles.headerText}>
            {back}
            <h1 ref={heading} tabIndex={-1} className={pageStyles.title}>
              {revealHidden(title)}
            </h1>
            {request && <p className={styles.request}>{revealHidden(request)}</p>}
          </div>
          <div className={pageStyles.actions}>
            <PullRequestButton pullRequest={run.pull_request} />
            {live && chat !== null && chatThere && (
              <Button size="sm" data-field="open-chat" onClick={() => openRunChat(run.workspace_id, chat)}>
                <Icon name="chat" size={14} />
                <span>{t("open_chat")}</span>
              </Button>
            )}
            {!over &&
              (confirming ? (
                <>
                  <span className={styles.ask}>{t("stop_question")}</span>
                  <Button size="sm" variant="destructive" data-field="stop-confirm" disabled={stopping} onClick={() => void stop()}>
                    {t("stop_confirm")}
                  </Button>
                  <Button ref={keep} size="sm" variant="ghost" onClick={() => setConfirming(false)}>
                    {tc("cancel")}
                  </Button>
                </>
              ) : (
                <Button ref={stopButton} size="sm" data-field="stop" onClick={() => setConfirming(true)}>
                  <Icon name="stop" size={14} />
                  <span>{t("stop")}</span>
                </Button>
              ))}
          </div>
        </header>

        <div className={styles.status} data-phase={status.phase}>
          <AgentStatus state={RUN_PHASE_GLYPH[status.phase]} decorative />
          <div role="status" className={styles.statusText}>
            <strong>{status.headline}</strong> <span>{status.detail}</span>
          </div>
          {elapsed !== null && (
            <span className={styles.time}>
              {!over && <span className={styles.srOnly}>{t("time_so_far")} </span>}
              {formatElapsedCompact(elapsed)}
            </span>
          )}
        </div>
        {asker?.chat_session_id && live && (
          <div>
            <Button size="sm" variant="primary" onClick={() => openRunChat(run.workspace_id, asker.chat_session_id!)}>
              {t("open_bot_chat", { name: agentName(asker) })}
            </Button>
          </div>
        )}
        {error && (
          <div className={pageStyles.errorRow}>
            <span role="alert" className={pageStyles.error}>
              {t("load_failed", { message: error })}
            </span>
            <Button size="sm" onClick={reload}>
              {tw("reload")}
            </Button>
          </div>
        )}
        {deaf && (
          <div className={pageStyles.errorRow}>
            <span role="alert" className={pageStyles.error}>
              {t("not_live")}
            </span>
            <Button size="sm" onClick={reload}>
              {tw("reload")}
            </Button>
          </div>
        )}
        {stopError && (
          <p role="alert" className={styles.error}>
            {stopError}
          </p>
        )}
        {elsewhere !== null && (
          <div role="status" className={styles.closed}>
            <p>
              {closedAnswer
                ? t("answered_elsewhere", {
                    answer: answeredWord(
                      tw,
                      definition,
                      run.history.find((v) => v.step === closedAnswer.step && closedAnswer.action_id.startsWith(`${v.visit}/`)),
                      closedAnswer.answer,
                    ),
                  })
                : t("question_closed")}
            </p>
            {unsent && (
              <>
                <p className={styles.note}>{t("unsent")}</p>
                <pre className={styles.text}>{unsent}</pre>
              </>
            )}
          </div>
        )}
        {run.question && (
          <RunQuestion
            key={run.question.action_id}
            run={run}
            question={run.question}
            definition={definition}
            onRun={apply}
            nameOf={nameOf}
            onSending={setSending}
            onSettled={settle}
          />
        )}
        {!hasWorkflow && <p className={styles.note}>{t("no_workflow")}</p>}

        <div ref={split} className={beside && hasWorkflow ? pageStyles.split : styles.stacked}>
          {hasWorkflow && (
            <div style={beside ? mapStyle : undefined}>
              <WorkflowMap
                definition={definition}
                selectedStep={picked}
                onSelectStep={setSelected}
                onMapWidth={setMapWidth}
                decorateStep={decorate}
                lineTone={lineTone}
              />
            </div>
          )}
          <div className={beside && hasWorkflow ? styles.aside : styles.below}>
            {picked !== null && (
              <Surface as="section" className={styles.panel} aria-label={stepTitle(definition, picked)} data-testid="run-step">
                <div className={styles.panelHead}>
                  <h2 className={styles.sectionTitle}>{stepTitle(definition, picked)}</h2>
                  <Button size="sm" variant="ghost" aria-label={tc("close")} onClick={() => setSelected(null)}>
                    <Icon name="close" size={14} />
                  </Button>
                </div>
                {visitsOfPicked.length === 0 ? (
                  <p className={styles.note}>{t("step.not_reached")}</p>
                ) : (
                  <ol className={styles.entries}>
                    {visitsOfPicked.map((visit) => (
                      <VisitEntry
                        key={visit.visit}
                        run={run}
                        definition={definition}
                        visit={visit}
                        now={now}
                        heading={t("round", { round: visit.round })}
                      />
                    ))}
                  </ol>
                )}
              </Surface>
            )}
            <Surface as="section" className={styles.panel} aria-label={t("history")}>
              <h2 className={styles.sectionTitle}>{t("history")}</h2>
              {run.history.length === 0 ? (
                <p className={styles.note}>{t("history_empty")}</p>
              ) : (
                <ol className={styles.entries} data-testid="run-history">
                  {[...run.history].reverse().map((visit) => (
                    <VisitEntry key={visit.visit} run={run} definition={definition} visit={visit} now={now} />
                  ))}
                </ol>
              )}
            </Surface>
          </div>
        </div>
      </div>
    </div>
  );
}
