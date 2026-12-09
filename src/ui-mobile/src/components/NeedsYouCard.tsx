import { useTranslation } from "react-i18next";
import { Card, IconButton, PillButton, PillRow, StatusGlyph } from "../design";
import { shortAgo, useNow } from "../shell/time";
import styles from "./NeedsYouCard.module.css";

/** What a needs-you card shows, whether it came from the Inbox feed or from a chat's pending controls. */
export interface PromptView {
  id: string;
  kind: "question" | "plan" | "permission";
  /** The workspace or chat the agent is in. */
  title: string;
  /** The repository, when known. */
  repository: string | null;
  /** The first question, or the command a permission prompt wants to run. */
  body: string | null;
  /** The tool a permission prompt names. */
  toolName: string | null;
  /** Steps in a plan, when the host says. */
  stepCount: number | null;
  waitingSince: number | null;
}

export interface NeedsYouCardProps {
  prompt: PromptView;
  /** An answer is in flight: the actions are off so a double tap sends once. */
  busy: boolean;
  /** Open the chat this prompt belongs to. Omit inside the chat itself. */
  onOpen?: () => void;
  onAnswer: () => void;
  onReviewPlan: () => void;
  onApprove: () => void;
  onDeny: () => void;
  onAllow: () => void;
}

/**
 * One thing an agent is waiting on, with its primary action inline: Answer,
 * Review plan and Approve, or Deny and Allow once. Only Approve is coral.
 */
export function NeedsYouCard({ prompt, busy, onOpen, onAnswer, onReviewPlan, onApprove, onDeny, onAllow }: NeedsYouCardProps) {
  const { t } = useTranslation("inbox");
  const { t: tShell } = useTranslation("shell");
  const now = useNow();
  const age = shortAgo(tShell, prompt.waitingSince, now);
  const what =
    prompt.kind === "question"
      ? t("kind_question")
      : prompt.kind === "plan"
        ? prompt.stepCount !== null
          ? t("kind_plan_steps", { count: prompt.stepCount })
          : t("kind_plan")
        : t("kind_permission", { tool: prompt.toolName ?? t("tool_unknown") });
  const subtitle = [prompt.repository, what, age].filter((p): p is string => Boolean(p)).join(" · ");

  return (
    <Card as="article" variant={prompt.kind === "question" ? "ask" : "plain"}>
      <div className={styles.head}>
        <StatusGlyph state={prompt.kind === "plan" ? "plan" : "needs-you"} size="lg" />
        <div className={styles.text}>
          <h3 className={styles.title}>{prompt.title}</h3>
          <p className={styles.subtitle}>{subtitle}</p>
        </div>
        {onOpen ? <IconButton icon="chevron-right" variant="plain" label={t("open_chat", { title: prompt.title })} onPress={onOpen} /> : null}
      </div>
      {prompt.body ? (
        <p className={prompt.kind === "permission" ? styles.command : styles.question}>{prompt.body}</p>
      ) : null}
      <PillRow>
        {prompt.kind === "question" ? <PillButton label={t("answer")} disabled={busy} onPress={onAnswer} /> : null}
        {prompt.kind === "plan" ? (
          <>
            <PillButton label={t("review_plan")} variant="ghost" disabled={busy} onPress={onReviewPlan} />
            <PillButton label={t("approve")} variant="primary" disabled={busy} onPress={onApprove} />
          </>
        ) : null}
        {prompt.kind === "permission" ? (
          <>
            <PillButton label={t("deny")} variant="ghost" disabled={busy} onPress={onDeny} />
            <PillButton label={t("allow_once")} disabled={busy} onPress={onAllow} />
          </>
        ) : null}
      </PillRow>
    </Card>
  );
}
