import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Chip, GroupedList, ListRow, PillButton, PillRow, SectionHeader, StatusGlyph } from "../design";
import {
  errorMessage,
  INBOX_FEATURE,
  useConnectionStatus,
  useFeatureGate,
  useInbox,
  useMobileClient,
  type InboxAnswer,
  type NeedsYouItem,
  type RunningItem,
} from "../client";
import { lastingOptions } from "../chat/pending";
import { NeedsYouCard, usePromptAccess, type PromptView } from "../components/NeedsYouCard";
import { QuestionSheet } from "../components/QuestionSheet";
import { ConnectionBanner } from "../shell/ConnectionBanner";
import { Notice } from "../shell/Notice";
import { shortAgo, useNow } from "../shell/time";
import type { ActiveConnection } from "../types";
import styles from "./InboxScreen.module.css";

export interface InboxScreenProps {
  machine: ActiveConnection;
  onPairAgain: () => void;
  onOpenChat: (chat: { chatSessionId: string; workspaceId: string; title: string | null }) => void;
  onReviewPlan: (plan: { chatSessionId: string; workspaceId: string; toolUseId: string; title: string | null }) => void;
}

type QuestionItem = Extract<NeedsYouItem, { kind: "question" }>;

function promptOf(item: NeedsYouItem, fallbackTitle: string): PromptView {
  return {
    id: item.id,
    kind: item.kind,
    title: item.workspaceName ?? fallbackTitle,
    repository: item.repositoryName,
    body:
      item.kind === "question"
        ? (item.questions[0]?.question ?? null)
        : item.kind === "permission"
          ? item.target
          : null,
    toolName: item.kind === "permission" ? item.toolName : null,
    isCommand: item.kind === "permission" && item.toolName === "Bash",
    stepCount: item.kind === "plan" ? item.stepCount : null,
    waitingSince: item.waitingSince,
    lasting: item.kind === "permission" ? lastingOptions(item.permissionOptions) : null,
  };
}

/**
 * The first tab: what is waiting on you, each with its primary action inline,
 * then the agents that are running, one live line each. Gated by the host's
 * `inbox` feature; keeps the last feed (with "last updated") when the link drops.
 */
export function InboxScreen({ machine, onPairAgain, onOpenChat, onReviewPlan }: InboxScreenProps) {
  const { t } = useTranslation("inbox");
  const { t: tShell } = useTranslation("shell");
  const client = useMobileClient();
  const session = client.session(machine.id);
  const status = useConnectionStatus(machine.id);
  const gate = useFeatureGate(machine.id, INBOX_FEATURE);
  const inbox = useInbox(machine.id);
  const access = usePromptAccess(machine.id, INBOX_FEATURE);
  const now = useNow();
  const [sheet, setSheet] = useState<QuestionItem | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);

  const connected = status?.state === "connected";

  // `inSheet`: the sheet shows a failure itself, so the page does not repeat it.
  const answer = async (item: NeedsYouItem, a: InboxAnswer, inSheet = false): Promise<string | null> => {
    setFailure(null);
    setNote(null);
    const outcome = await session.inbox.answer(item.id, a);
    if (outcome.status === "failed") {
      const message = errorMessage(outcome.error);
      if (!inSheet) setFailure(message);
      return message;
    }
    if (outcome.status === "gone") setNote(t("already_answered"));
    return null;
  };

  let content;
  if (inbox.feed) {
    const { needsYou, running } = inbox;
    content = (
      <>
        {failure ? (
          <div role="alert" className={styles.alert}>
            <Chip variant="bad" icon="warning">
              {t("answer_failed")}
            </Chip>
            <span>{failure}</span>
          </div>
        ) : null}
        {note ? <p className={styles.note}>{note}</p> : null}
        {needsYou.length === 0 && running.length === 0 ? (
          <Notice glyph="done" title={t("empty_title")} body={t("empty_body")} />
        ) : null}
        {needsYou.length > 0 ? (
          <section className={styles.section} aria-label={t("needs_you")}>
            <SectionHeader title={t("needs_you_count", { count: needsYou.length })} />
            {needsYou.map((item) => (
              <NeedsYouCard
                key={item.id}
                prompt={promptOf(item, t("workspace_fallback"))}
                canAct={access[item.kind]}
                busy={inbox.answering.has(item.id) || !connected}
                onOpen={() =>
                  onOpenChat({ chatSessionId: item.chatSessionId, workspaceId: item.workspaceId, title: item.workspaceName })
                }
                onAnswer={() => item.kind === "question" && setSheet(item)}
                onReviewPlan={() =>
                  onReviewPlan({
                    chatSessionId: item.chatSessionId,
                    workspaceId: item.workspaceId,
                    toolUseId: item.toolUseId,
                    title: item.workspaceName,
                  })
                }
                onApprove={() => void answer(item, { kind: "plan", approved: true })}
                onDeny={() => void answer(item, { kind: "permission", approved: false })}
                onAllow={(optionId) => void answer(item, { kind: "permission", approved: true, optionId })}
              />
            ))}
          </section>
        ) : null}
        {running.length > 0 ? (
          <section className={styles.section} aria-label={t("running")}>
            <SectionHeader title={t("running_count", { count: running.length })} />
            <GroupedList label={t("running_list")}>
              {running.map((r) => (
                <ListRow
                  key={r.id}
                  leading={<StatusGlyph state="running" size="lg" />}
                  title={r.title ?? r.workspaceName ?? t("workspace_fallback")}
                  subtitle={liveLine(r, t("running_line_idle"))}
                  meta={shortAgo(tShell, r.startedAt, now)}
                  onPress={() => onOpenChat({ chatSessionId: r.chatSessionId, workspaceId: r.workspaceId, title: r.title })}
                />
              ))}
            </GroupedList>
          </section>
        ) : null}
      </>
    );
  } else if (gate === "unsupported") {
    content = <Notice glyph="sleeping" title={tShell("update_title")} body={tShell("update_body", { feature: t("title"), name: machine.name })} />;
  } else if (inbox.error && connected) {
    content = (
      <Notice
        glyph="stopped"
        title={t("error_title")}
        body={errorMessage(inbox.error)}
        actions={
          <PillRow>
            <PillButton label={t("retry")} onPress={() => void session.inbox.refresh()} />
          </PillRow>
        }
      />
    );
  } else if (status?.state === "auth_failed") {
    content = null; // the banner says why
  } else if (status && status.state !== "connected" && status.state !== "connecting") {
    content = <Notice glyph="sleeping" title={t("nothing_loaded_title")} body={t("nothing_loaded_body", { name: machine.name })} />;
  } else {
    content = <Notice glyph="idle" title={tShell("checking_title")} body={tShell("checking_body", { name: machine.name })} />;
  }

  return (
    <>
      <ConnectionBanner connectionId={machine.id} name={machine.name} onPairAgain={onPairAgain} />
      {content}
      {sheet ? (
        <QuestionSheet
          open
          questions={sheet.questions}
          onClose={() => setSheet(null)}
          onSubmit={async (answers, optionId) => {
            const failed = await answer(sheet, { kind: "question", answers, optionId }, true);
            if (failed === null) setSheet(null);
            return failed;
          }}
        />
      ) : null}
    </>
  );
}

function liveLine(r: RunningItem, idle: string): string {
  const parts = [r.latestTool, r.latestTarget].filter((p): p is string => Boolean(p));
  return parts.length > 0 ? parts.join(" · ") : idle;
}
