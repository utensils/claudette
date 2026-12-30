import { useTranslation } from "react-i18next";
import { isAlways, type AcpOption } from "../chat/pending";
import { useCan } from "../client";
import { lastingOptionLabel } from "../utils/agentOptionName";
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
  /** The agent wants to run a shell command: shown inline as "wants to run `cmd`". */
  isCommand?: boolean;
  /** The tool a permission prompt names. */
  toolName: string | null;
  /** Steps in a plan, when the host says. */
  stepCount: number | null;
  waitingSince: number | null;
  /** The agent's options to offer by name in place of Allow once (`lastingOptions`). */
  lasting?: AcpOption[] | null;
}

/** Which kinds of prompt this phone's role may act on. Unknown role allows all (the host still checks). */
export type PromptAccess = Record<PromptView["kind"], boolean>;

/**
 * Role gating for the card's actions, the same way Send and Stop are gated:
 * answering needs the collaborator role, approving a plan or a permission the
 * approver role. `feature` is the host feature the screen already requires.
 */
export function usePromptAccess(connectionId: string, feature: string): PromptAccess {
  const question = useCan(connectionId, feature, "submit_agent_answer");
  const plan = useCan(connectionId, feature, "submit_plan_approval");
  const permission = useCan(connectionId, feature, "submit_agent_approval");
  return { question, plan, permission };
}

export interface NeedsYouCardProps {
  prompt: PromptView;
  /** False when the role cannot act on this kind: the card is read-only, with a "view only" line. */
  canAct: boolean;
  /** An answer is in flight: the actions are off so a double tap sends once. */
  busy: boolean;
  /** Open the chat this prompt belongs to. Omit inside the chat itself. */
  onOpen?: () => void;
  onAnswer: () => void;
  onReviewPlan: () => void;
  onApprove: () => void;
  onDeny: () => void;
  /** `optionId`: the option chosen by name, when the prompt has `lasting` ones. */
  onAllow: (optionId?: string) => void;
}

/**
 * One thing an agent is waiting on, with its primary action inline: Answer,
 * Review plan and Approve, or Deny and Allow once. Only Approve is coral.
 * An agent that cannot allow a request just once gets its own options, each
 * with what it grants in our words before the agent's name for it.
 */
export function NeedsYouCard({ prompt, canAct, busy, onOpen, onAnswer, onReviewPlan, onApprove, onDeny, onAllow }: NeedsYouCardProps) {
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
        : prompt.isCommand
          ? t("kind_permission_command")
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
      {prompt.body && prompt.kind === "permission" && prompt.isCommand ? (
        <p className={styles.question}>
          {t("wants_to_run")} <code className={styles.inlineCode}>{prompt.body}</code>
        </p>
      ) : prompt.body ? (
        <p className={prompt.kind === "permission" ? styles.command : styles.question}>{prompt.body}</p>
      ) : null}
      {canAct && prompt.kind === "permission" && prompt.lasting ? (
        <p className={styles.viewOnly}>{t(prompt.lasting.length > 0 ? "not_once" : "no_allow")}</p>
      ) : null}
      {!canAct ? (
        <p className={styles.viewOnly}>{t("view_only")}</p>
      ) : (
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
            {prompt.lasting ? (
              prompt.lasting.map((o, index) => (
                <PillButton
                  key={`${index}:${o.optionId}`}
                  className={styles.lasting}
                  label={lastingOptionLabel(t(isAlways(o) ? "allow_always" : "allow_lasting"), o.name)}
                  disabled={busy}
                  onPress={() => onAllow(o.optionId)}
                />
              ))
            ) : (
              <PillButton label={t("allow_once")} disabled={busy} onPress={() => onAllow()} />
            )}
          </>
        ) : null}
      </PillRow>
      )}
    </Card>
  );
}
