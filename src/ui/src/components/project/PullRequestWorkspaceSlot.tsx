import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { useVisibleNow } from "../../hooks/useVisibleNow";
import { useAppStore } from "../../stores/useAppStore";
import { reviewLaunchKey, type ReviewLaunchArgs } from "../../stores/slices/reviewLaunchSlice";
import type { PullRequest } from "../../types/plugin";
import type { ReviewChange } from "../../types/reviewState";
import { subagentSessionKey } from "../../types/subagent";
import type { Workspace } from "../../types/workspace";
import { agentStatusState, type AgentStatusState } from "../../utils/agentStatusState";
import { activeReview, pullRequestRelation, reviewedAtMs } from "../../utils/reviewState";
import { AgentStatus, LoadingLabel } from "../ui";
import { ReviewSplitButton } from "./ReviewSplitButton";
import { formatDay, formatRunning } from "./reviewTime";
import { startReview } from "./startReview";
import styles from "./ReviewControls.module.css";

export interface PullRequestWorkspaceSlotProps {
  repoId: string;
  pr: PullRequest;
  currentUser: string | null | undefined;
  /** The answer of `listReviewChanges`, as far as it is there. */
  changes: readonly ReviewChange[];
}

/** The "Your workspace" cell: the user's relationship to one PR, and the way
 *  to start a review without leaving the page. */
export function PullRequestWorkspaceSlot({
  repoId,
  pr,
  currentUser,
  changes,
}: PullRequestWorkspaceSlotProps) {
  const { t, i18n } = useTranslation();
  const workspaces = useAppStore((s) => s.workspaces);
  const links = useAppStore((s) => s.workspaceScmLinks);
  const sessionsByWorkspace = useAppStore((s) => s.sessionsByWorkspace);
  const launchKey = reviewLaunchKey(repoId, pr.number);
  const launch = useAppStore((s) => s.reviewLaunches[launchKey]);
  const setupSkipped = useAppStore((s) => s.reviewSetupSkipped);
  const approvals = useAppStore((s) => s.agentApprovals);
  const questions = useAppStore((s) => s.agentQuestions);
  const childControls = useAppStore((s) => s.subagentControls);
  const cell = useRef<HTMLDivElement>(null);

  const relation = pullRequestRelation({
    pr,
    repoId,
    workspaces,
    links,
    sessionsByWorkspace,
    changes,
    currentUser,
  });
  const review = activeReview(links, workspaces, repoId, pr.number);
  const underWay = relation.kind === "reviewing" || relation.kind === "needs_you";
  const now = useVisibleNow(
    relation.kind === "reviewing" ||
      relation.kind === "reviewed" ||
      relation.kind === "reviewed_before",
  );

  // A review that started after a failed click makes its reason stale, and so
  // does a workspace of your own on the branch.
  const ownWorkspace = relation.kind === "own_workspace";
  const runStartedAt = review?.link.review_run?.started_at;
  const failedAt = launch?.status === "failed" ? launch.failedAt : null;
  useEffect(() => {
    if (failedAt === null) return;
    if (ownWorkspace || (runStartedAt && Date.parse(runStartedAt) > failedAt)) {
      useAppStore.getState().endReviewLaunch(launchKey);
    }
  }, [failedAt, ownWorkspace, runStartedAt, launchKey]);

  const start = (args: ReviewLaunchArgs) => {
    // The button gives way to the pending state; keep the focus in the cell.
    cell.current?.focus();
    void startReview(args);
  };

  const split = (label: string, primaryArgs?: ReviewLaunchArgs) => (
    <ReviewSplitButton
      repoId={repoId}
      pr={pr}
      label={label}
      primaryArgs={primaryArgs}
      onStart={start}
    />
  );

  const openWorkspace = (workspace: Workspace, sessionId: string | undefined) => {
    const store = useAppStore.getState();
    store.selectWorkspace(workspace.id);
    if (sessionId) store.selectSession(workspace.id, sessionId);
  };

  const link = (
    workspace: Workspace,
    glyph: AgentStatusState,
    state: string | null,
    sessionId?: string,
  ) => (
    <>
      <button
        type="button"
        className={styles.workspaceLink}
        title={workspace.name}
        aria-label={
          state
            ? t("pr_ws_link_aria", { name: workspace.name, state })
            : t("repo_link_badge_aria", { name: workspace.name })
        }
        onClick={(e) => {
          // The second click of a double click on "Review" can land here.
          if (e.detail > 1) return;
          openWorkspace(workspace, sessionId);
        }}
      >
        <AgentStatus state={glyph} decorative />
        <span className={styles.workspaceName}>{workspace.name}</span>
      </button>
      {state && <span className={styles.sub}>{state}</span>}
    </>
  );

  const reviewSession = review?.link.review_run?.chat_session_id;
  const restingGlyph = (workspace: Workspace): AgentStatusState =>
    workspace.sleeping ? "sleeping" : "done";

  const day = (atMs: number) => formatDay(atMs, now, i18n.language);

  const body = () => {
    switch (relation.kind) {
      case "needs_you": {
        // The row opens the workspace at what is waiting.
        const asking = sessionsByWorkspace[relation.workspace.id]?.find(
          (s) => s.needs_attention,
        );
        const sessionId = asking?.id ?? reviewSession;
        // A child agent's requests are held apart from the session's own.
        const tools = asking
          ? (childControls[subagentSessionKey(null, asking.id)] ?? []).map(
              (c) => c.tool_name,
            )
          : [];
        const plan = asking?.attention_kind === "Plan" || tools.includes("ExitPlanMode");
        const approval =
          !!asking &&
          (!!approvals[asking.id] ||
            tools.some((tool) => tool !== "ExitPlanMode" && tool !== "AskUserQuestion"));
        const question =
          !!asking && (!!questions[asking.id] || tools.includes("AskUserQuestion"));
        const text = plan
          ? t("pr_ws_plan")
          : approval
            ? t("pr_ws_approval")
            : question
              ? t("pr_ws_question")
              : t("pr_ws_waiting");
        return link(relation.workspace, plan ? "plan" : "needs-you", text, sessionId);
      }
      case "reviewing": {
        const since = relation.startedAt ? Date.parse(relation.startedAt) : NaN;
        const text = Number.isNaN(since)
          ? t("pr_ws_reviewing_unknown")
          : t("pr_ws_reviewing", {
              time: formatRunning(
                since,
                now,
                (n) => t("time_ago_minutes", { n }),
                (n) => t("time_ago_hours", { n }),
              ),
            });
        return link(relation.workspace, "running", text, reviewSession);
      }
      case "own_workspace": {
        const sessions = sessionsByWorkspace[relation.workspace.id] ?? [];
        const asking = sessions.find((s) => s.needs_attention);
        const glyph = agentStatusState({
          agentStatus: relation.workspace.agent_status,
          needsAttention: !!asking,
          attentionKind: asking?.attention_kind,
          sleeping: relation.workspace.sleeping,
        });
        return link(relation.workspace, glyph, t("pr_ws_yours"), asking?.id);
      }
      case "unfinished":
        return (
          <>
            {link(
              relation.workspace,
              "stopped",
              t(relation.state === "stopped" ? "pr_ws_stopped" : "pr_ws_failed"),
              reviewSession,
            )}
            {split(t("pr_ws_review_again"))}
          </>
        );
      case "review_unknown":
        return (
          <>
            {link(relation.workspace, "idle", t("pr_ws_review_workspace"))}
            {split(t("pr_ws_review_again"))}
          </>
        );
      case "new_commits":
        return (
          <>
            {split(
              relation.count
                ? t("pr_ws_review_new", { count: relation.count })
                : t("pr_ws_review_changes"),
            )}
            {link(relation.workspace, restingGlyph(relation.workspace), null)}
          </>
        );
      case "reviewed": {
        const atMs = reviewedAtMs(relation.link);
        const when = atMs === null ? null : day(atMs);
        const key = relation.upToDate ? "pr_ws_nothing_new" : "pr_ws_reviewed";
        const text = !when
          ? t("pr_ws_reviewed")
          : when.relative
            ? t(`${key}_relative`, { when: when.text })
            : t(`${key}_date`, { date: when.text });
        return link(relation.workspace, restingGlyph(relation.workspace), text);
      }
      case "reviewed_before": {
        const when = relation.atMs === null ? null : day(relation.atMs);
        return (
          <>
            {split(t("pr_ws_review_again"))}
            <span className={styles.sub}>
              {!when
                ? t("pr_ws_you_reviewed")
                : when.relative
                  ? t("pr_ws_you_reviewed_relative", { when: when.text })
                  : t("pr_ws_you_reviewed_date", { date: when.text })}
            </span>
          </>
        );
      }
      case "not_reviewed":
        return split(t("pr_ws_review"));
    }
  };

  const content = () => {
    // What the backend says is under way beats the click's own state.
    if (underWay) return body();
    if (launch?.status === "pending") {
      return (
        <>
          {review && link(review.workspace, "running", null)}
          <LoadingLabel label={t("pr_ws_starting")} />
        </>
      );
    }
    if (launch?.status === "failed") {
      return (
        <>
          {review &&
            link(review.workspace, launch.failure.kind === "busy" ? "running" : "stopped", null)}
          {/* The same as was asked; the arrow changes it. */}
          {split(t("pr_ws_try_again"), launch.args)}
          <span className={styles.error} role="alert">
            {launch.failure.kind === "busy"
              ? t("pr_ws_busy")
              : t("pr_ws_start_failed", { error: launch.failure.message })}
          </span>
        </>
      );
    }
    return body();
  };

  const workspace = "workspace" in relation ? relation.workspace : review?.workspace;
  // Only a clear "not a fork" is trusted, as in the backend.
  const forkCode =
    pr.is_fork !== false &&
    relation.kind !== "own_workspace" &&
    workspace?.code_trust !== "trusted";

  return (
    <div ref={cell} className={styles.cell} tabIndex={-1}>
      {content()}
      {forkCode && <span className={styles.sub}>{t("pr_ws_fork")}</span>}
      {workspace && setupSkipped[workspace.id] && (
        <span className={styles.sub}>{t("pr_ws_setup_skipped")}</span>
      )}
    </div>
  );
}
