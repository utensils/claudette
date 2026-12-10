import { useTranslation } from "react-i18next";
import type { NeedItem, ReviewLoopAnswer } from "../../client";
import { Card, Chip, PillButton, PillRow } from "../../design";
import { money } from "./format";
import { shortDuration, type Decision } from "./model";
import styles from "./Factories.module.css";

/** What happened to a decision this card sent. No entry: nothing sent yet. */
export type Outcome =
  | { kind: "busy" }
  /** Sent and accepted; the card goes when the next fetch no longer lists it. */
  | { kind: "done" }
  /** The host says it was decided already, here or elsewhere. */
  | { kind: "already" }
  /** Refused or not sent. Nothing is marked done and the buttons come back. */
  | { kind: "failed"; message: string };

export interface NeedCardProps {
  item: NeedItem;
  decision: Decision;
  /** False for a role that may not decide: the card is read-only. */
  canDecide: boolean;
  outcome: Outcome | undefined;
  onApprove: () => void;
  onDone: () => void;
  onReply: () => void;
  onAnswer: (answer: ReviewLoopAnswer) => void;
  /** Read the item's rounds again, for an ask that could not be checked. */
  onRetry: () => void;
}

const ANSWER_KEY = {
  run_round: "answer_run_round",
  accept: "answer_accept",
  take_over: "answer_take_over",
} as const satisfies Record<ReviewLoopAnswer, string>;

/**
 * One thing waiting on the owner. The decision buttons exist only for a role
 * that may decide and only while the card can still be answered. Coral marks
 * the one primary action: Approve, or a review loop's first answer. A lead's
 * ask has none (the desktop offers Done and Reply side by side).
 */
export function NeedCard({ item, decision, canDecide, outcome, onApprove, onDone, onReply, onAnswer, onRetry }: NeedCardProps) {
  const { t } = useTranslation("factories");
  const { t: tShell } = useTranslation("shell");
  const busy = outcome?.kind === "busy";
  const settled = outcome?.kind === "done" || outcome?.kind === "already";
  const actionable = decision.type !== "readOnly" && canDecide && !settled;

  const heading =
    decision.type === "approval"
      ? t("need_approval")
      : decision.type === "leadAsk"
        ? t("need_lead_ask")
        : decision.type === "loopAsk"
          ? t("need_review_loop")
          : item.kind === "question"
            ? t("need_question")
            : t("need_other");
  const context = [
    item.task_title,
    item.pr_number !== null ? t("pr_number", { number: item.pr_number }) : null,
    item.review && item.review.reviewers > 0 ? t("review_tally", { approve: item.review.approve, reviewers: item.review.reviewers }) : null,
    item.waiting_seconds > 0 ? t("waiting", { age: shortDuration(tShell, item.waiting_seconds) }) : null,
  ].filter((p): p is string => Boolean(p));

  return (
    <Card as="article" variant="ask">
      <div role="group" aria-label={`${heading}: ${item.summary}`} className={styles.need}>
        <h3 className={styles.needTitle}>{heading}</h3>
        <p className={styles.needBody}>{item.summary}</p>
        {context.length > 0 ? <p className={styles.meta}>{context.join(" · ")}</p> : null}
        {decision.type === "loopAsk" && decision.costUsd !== null ? <p className={styles.meta}>{t("rounds_cost", { cost: money(decision.costUsd) })}</p> : null}
        {decision.type === "readOnly" ? <p className={styles.meta}>{t(`readonly_${decision.reason}`)}</p> : null}
        {decision.type === "readOnly" && decision.reason === "unchecked" ? (
          <PillRow>
            <PillButton variant="ghost" label={tShell("retry")} onPress={onRetry} />
          </PillRow>
        ) : null}
        {decision.type !== "readOnly" && !canDecide ? <p className={styles.meta}>{tShell("view_only", { action: t("action_decide") })}</p> : null}
        {actionable ? (
          <PillRow>
            {decision.type === "approval" ? (
              <PillButton variant="primary" label={decision.mergeAfterApproval ? t("approve_merge") : t("approve")} disabled={busy} onPress={onApprove} />
            ) : null}
            {decision.type === "leadAsk" ? (
              <>
                <PillButton label={t("reply")} disabled={busy} onPress={onReply} />
                <PillButton label={t("done")} disabled={busy} onPress={onDone} />
              </>
            ) : null}
            {decision.type === "loopAsk"
              ? decision.options.map((answer, i) => (
                  <PillButton key={answer} variant={i === 0 ? "primary" : "default"} label={t(ANSWER_KEY[answer])} disabled={busy} onPress={() => onAnswer(answer)} />
                ))
              : null}
          </PillRow>
        ) : null}
        {outcome?.kind === "busy" ? (
          <p role="status" className={styles.meta}>
            {t("sending")}
          </p>
        ) : null}
        {outcome?.kind === "done" ? (
          <div role="status">
            <Chip variant="ok" icon="check">
              {t("sent")}
            </Chip>
          </div>
        ) : null}
        {outcome?.kind === "already" ? (
          <div role="status">
            <Chip variant="neutral">{t("already_decided")}</Chip>
          </div>
        ) : null}
        {outcome?.kind === "failed" ? (
          <div role="alert" className={styles.feedback}>
            <Chip variant="bad" icon="warning">
              {t("not_sent")}
            </Chip>
            <span className={styles.meta}>{outcome.message}</span>
          </div>
        ) : null}
      </div>
    </Card>
  );
}
