import { useId, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import type { WorkflowDefinition } from "../../../types/workflowDefinitions";
import type {
  WorkflowRunDetail,
  WorkflowStepVisit,
} from "../../../types/workflowRuns";
import { formatElapsedCompact } from "../../../utils/format";
import { revealHidden } from "../../../utils/revealInvisible";
import { AgentStatus, Icon } from "../../ui";
import { CommandOutput } from "./CommandOutput";
import { CommandProblemDetail } from "./CommandProblemDetail";
import { commandProblem, isCommandStep, noResult } from "./commandText";
import { whyNoPullRequest } from "./pullRequestText";
import { PlainText } from "./PlainText";
import { openCommit, openRunChat } from "./runLinks";
import {
  agentName,
  agentsOfVisit,
  exitOf,
  findingsOfVisit,
  planOfVisit,
  problemText,
  reportText,
  secondsBetween,
  stepTitle,
  visitStatus,
  visitText,
  type Finding,
} from "./runModel";
import styles from "./Run.module.css";

/** The mark of a visit or a step. The words beside it say the same. */
export function StatusMark({ status }: { status: WorkflowStepVisit["status"] }) {
  switch (status) {
    case "running":
      return <AgentStatus state="running" decorative />;
    case "needs_owner":
      return <AgentStatus state="needs-you" decorative />;
    case "done":
      return <Icon name="check" size={14} className={styles.good} />;
    case "problem":
      return <Icon name="warning" size={14} className={styles.bad} />;
    case "replaced":
      return <Icon name="refresh" size={14} className={styles.muted} />;
    case "stopped":
      return <Icon name="stop" size={14} className={styles.muted} />;
    default:
      return <Icon name="remove" size={14} className={styles.muted} />;
  }
}

/** A part that opens in place. */
function Fold({ show, hide, children }: { show: string; hide: string; children: () => ReactNode }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  return (
    <div className={styles.fold}>
      <button type="button" className={styles.link} aria-expanded={open} aria-controls={open ? id : undefined} onClick={() => setOpen((v) => !v)}>
        {open ? hide : show}
      </button>
      {open && <div id={id}>{children()}</div>}
    </div>
  );
}

function Findings({ findings }: { findings: Finding[] }) {
  const { t } = useTranslation("workflowRun");
  return (
    <ol className={styles.findings}>
      {findings.map((f, i) => (
        <li key={i}>
          <div className={styles.findingHead}>
            {f.priority && <strong>{f.priority}</strong>}
            <code>{revealHidden(f.line === null ? f.path : `${f.path}:${f.line}`)}</code>
            <span className={styles.note}>{t("raised_by", { names: f.reviewers.join(", ") })}</span>
          </div>
          {f.words.map((w, j) => (
            <p key={j} className={styles.prose}>
              {revealHidden(w.scenario)}
              {w.fix.trim() && <span className={styles.fix}>{t("fix", { fix: revealHidden(w.fix) })}</span>}
            </p>
          ))}
        </li>
      ))}
    </ol>
  );
}

export interface VisitEntryProps {
  run: WorkflowRunDetail;
  definition: WorkflowDefinition | undefined;
  visit: WorkflowStepVisit;
  now: number;
  /** What to head it with; the step's title where left out. */
  heading?: string;
}

/** One time the run was at a step, and what it left behind. */
export function VisitEntry({ run, definition, visit, now, heading }: VisitEntryProps) {
  const { t } = useTranslation("workflowRun");
  const { t: tw } = useTranslation("workflows");
  const [changes, setChanges] = useState<"gone" | "failed" | null>(null);
  // A closed chat is no longer in the list, so there is nothing to open.
  const sessions = useAppStore((s) => s.sessionsByWorkspace[run.workspace_id]);
  const hasWorkspace = useAppStore((s) => s.workspaces.some((w) => w.id === run.workspace_id && w.status === "Active"));
  const own = visit.kind === "step";
  const agents = own ? agentsOfVisit(run.agents, visit.visit) : [];
  const nameOf = (handle: string) => {
    const agent = run.agents.find((a) => a.bot === handle);
    return agent ? agentName(agent) : revealHidden(handle);
  };
  const answer = run.answers.find((a) => a.step === visit.step && a.action_id.startsWith(`${visit.visit}/`));
  const plan = own ? planOfVisit(run, definition, visit) : null;
  const findings = own && visit.outcome === "blocking" ? findingsOfVisit(run, visit) : [];
  const answers = plan === null && findings.length === 0 ? agents.filter((a) => a.status === "finished" && reportText(a.report)) : [];
  const step = definition?.steps[visit.step];
  const writes = step?.type === "agents" && step.access === "write";
  const commit = writes && visit.status === "done" ? agents.find((a) => a.result_commit && a.result_commit !== a.commit)?.result_commit : null;
  const status = visitStatus(definition, visit);
  const exit = exitOf(definition, visit);
  const { command } = visit;
  const words = { t, tw };
  // A command's own time leaves out the wait for the workspace.
  let seconds: number | null = null;
  if (own && isCommandStep(definition, visit.step)) {
    if (command) seconds = command.duration_ms > 0 ? command.duration_ms / 1000 : null;
    else if (visit.status === "running" && run.waiting_for === null) seconds = secondsBetween(visit.started_at, null, now);
  } else if (step?.type !== "gate" && visit.kind !== "ask_owner") {
    seconds = secondsBetween(visit.started_at, visit.finished_at, now);
  }
  const why =
    command?.outcome.type === "no_result" ? noResult(words, command.outcome.reason.code, command) : null;
  // A command with a result says what happened itself.
  const asked = command ? null : commandProblem(words, definition, run, visit.problem, own ? visit.visit + 1 : visit.visit);
  // A try that is not the one being asked about can still have met something.
  const left = asked ? null : (visit.pull_request?.problem ?? null);
  // What it changed is said however it ended.
  const changed =
    why ?? (command?.changed_files || command?.changed_branch ? noResult(words, "changed_files", command) : null);
  const show = async (hash: string) => {
    setChanges(null);
    try {
      if ((await openCommit(run.workspace_id, hash)) === "gone") setChanges("gone");
    } catch {
      setChanges("failed");
    }
  };

  return (
    <li className={styles.entry} data-visit={visit.visit} data-status={status}>
      <span className={styles.mark}>
        <StatusMark status={status} />
      </span>
      <div className={styles.entryBody}>
        <span className={styles.entryTitle}>{heading ?? stepTitle(definition, visit.step)}</span>
        <span className={styles.note}>{visitText({ t, tw }, run, definition, visit)}</span>
        {exit && !exit.byOutcome && (
          <span className={styles.note}>
            {!visit.counted && <>{t("approval_not_counted")} </>}
            {t("went_to", { step: exit.to === null ? t("asked_how") : stepTitle(definition, exit.next) })}
          </span>
        )}
        {!command && visit.problem && !(visit.outcome && visit.kind === "step") && (
          <span className={styles.note}>{asked?.what ?? problemText(t, visit.problem, nameOf)}</span>
        )}
        {why && <span className={styles.note}>{why.what}</span>}
        {changed && (changed.also.length > 0 || changed.files.length > 0 || changed.error !== null) && (
          <CommandProblemDetail problem={changed} />
        )}
        {asked && visit.pull_request && <CommandProblemDetail problem={asked} />}
        {left && <span className={styles.note}>{whyNoPullRequest(t, left.code)}</span>}
        {left?.may_be_open && <span className={styles.warning}>{t("pull_request.unseen")}</span>}
        {command?.still_running && <span className={styles.warning}>{t("still_running")}</span>}
        {agents
          .filter((a) => a.status === "failed" && a.error)
          .map((a) => (
            <span key={a.action_id} className={styles.warning}>
              {t("bot_failed", { name: agentName(a), reason: revealHidden(a.error!) })}
            </span>
          ))}
        {answer?.comment && <PlainText text={answer.comment} label={t("your_words")} />}
        {plan !== null && (
          <Fold show={t("read_plan")} hide={t("hide_plan")}>
            {() => <PlainText text={plan} label={t("plan")} />}
          </Fold>
        )}
        {findings.length > 0 && (
          <Fold show={t("see_findings")} hide={t("hide_findings")}>
            {() => <Findings findings={findings} />}
          </Fold>
        )}
        {command && (command.duration_ms > 0 || command.output.text !== "") && (
          <Fold show={t("show_output")} hide={t("hide_output")}>
            {() => <CommandOutput key={command.action_id} runId={run.id} command={command} />}
          </Fold>
        )}
        {answers.map((a) => (
          <Fold key={a.action_id} show={t("show_answer", { name: agentName(a) })} hide={t("hide_answer", { name: agentName(a) })}>
            {() => <PlainText text={reportText(a.report)} />}
          </Fold>
        ))}
        {commit && hasWorkspace && (
          <button type="button" className={styles.link} onClick={() => void show(commit)}>
            {t("show_changes")}
          </button>
        )}
        {changes && (
          <span role="alert" className={styles.warning}>
            {t(changes === "gone" ? "changes_gone" : "changes_failed")}
          </span>
        )}
        {agents.map(
          (a) =>
            a.chat_session_id &&
            hasWorkspace &&
            (!sessions || sessions.some((s) => s.id === a.chat_session_id && s.status === "Active")) && (
              <button key={`chat:${a.action_id}`} type="button" className={styles.link} onClick={() => openRunChat(run.workspace_id, a.chat_session_id!)}>
                {t("open_bot_chat", { name: agentName(a) })}
              </button>
            ),
        )}
      </div>
      {seconds !== null && <span className={styles.time}>{formatElapsedCompact(seconds)}</span>}
    </li>
  );
}
