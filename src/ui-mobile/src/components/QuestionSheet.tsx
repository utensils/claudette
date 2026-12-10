import { useState } from "react";
import { useTranslation } from "react-i18next";
import { BottomSheet, Chip, PillButton, PillRow, StatusGlyph, TextInputRow } from "../design";
import type { AgentQuestion } from "../client";
import { DISMISSED_ANSWERS } from "../chat/dismiss";
import { ChoiceList, type Choice } from "./ChoiceList";
import styles from "./QuestionSheet.module.css";

const OTHER = "__other__";

export interface QuestionSheetProps {
  open: boolean;
  questions: readonly AgentQuestion[];
  /** Send the answers. Resolves to an error message, or `null` when it went. */
  onSubmit: (answers: Record<string, string>) => Promise<string | null>;
  /** Close without answering. The agent keeps waiting, and the prompt stays in the Inbox. */
  onClose: () => void;
}

interface Pick {
  chosen: ReadonlySet<string>;
  other: string;
}

const EMPTY: Pick = { chosen: new Set(), other: "" };

/** The answer for one question, or `null` when nothing is chosen. Several choices are comma-joined, as on the desktop. */
function answerOf(q: AgentQuestion, pick: Pick): string | null {
  const parts: string[] = [];
  q.options.forEach((o, i) => {
    if (pick.chosen.has(String(i))) parts.push(o.label);
  });
  if (pick.chosen.has(OTHER) && pick.other.trim()) parts.push(pick.other.trim());
  return parts.length > 0 ? parts.join(", ") : null;
}

/**
 * What to send for the questions, as the desktop's question card does: an
 * optional question left empty is sent as an empty string (the host drops it),
 * so an all-optional prompt left empty sends one empty string per question. A
 * required question left empty is left out, and if nothing at all was answered
 * the agent is told the prompt was dismissed, as the old screen did, so it
 * never waits on nobody.
 */
function answersFor(questions: readonly AgentQuestion[], picks: Record<number, Pick>): Record<string, string> {
  const answers: Record<string, string> = {};
  let answered = false;
  questions.forEach((question, i) => {
    const a = answerOf(question, picks[i] ?? EMPTY);
    if (a !== null) {
      answers[question.question] = a;
      answered = true;
    } else if (question.optional) {
      answers[question.question] = "";
    }
  });
  const allOptional = questions.length > 0 && questions.every((question) => question.optional);
  return answered || allOptional ? answers : DISMISSED_ANSWERS;
}

/**
 * An agent's questions, one at a time, as a sheet: each option with its
 * description, "Something else" for free text, Skip and Next. An optional
 * question says so and can be passed with nothing chosen. Dismissing the sheet
 * itself sends nothing.
 */
export function QuestionSheet({ open, questions, onSubmit, onClose }: QuestionSheetProps) {
  const { t } = useTranslation("question");
  const [index, setIndex] = useState(0);
  const [picks, setPicks] = useState<Record<number, Pick>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const total = questions.length;
  const q = questions[index];
  if (!q) return null;
  const pick = picks[index] ?? EMPTY;
  const isLast = index === total - 1;
  const current = answerOf(q, pick);

  const choices: Choice[] = [
    ...q.options.map((o, i) => ({ id: String(i), label: o.label, description: o.description })),
    { id: OTHER, label: t("something_else"), description: t("something_else_hint") },
  ];

  const toggle = (id: string) =>
    setPicks((prev) => {
      const cur = prev[index] ?? EMPTY;
      const chosen = new Set(q.multiSelect ? cur.chosen : []);
      if (q.multiSelect && cur.chosen.has(id)) chosen.delete(id);
      else chosen.add(id);
      return { ...prev, [index]: { ...cur, chosen } };
    });

  const finish = async (all: Record<number, Pick>) => {
    setBusy(true);
    setError(null);
    const failure = await onSubmit(answersFor(questions, all));
    setBusy(false);
    if (failure !== null) setError(failure);
  };

  const advance = (all: Record<number, Pick>) => {
    if (isLast) void finish(all);
    else setIndex(index + 1);
  };

  /** Skip leaves this question out, including anything already picked for it. */
  const skip = () => {
    const cleared = { ...picks, [index]: EMPTY };
    setPicks(cleared);
    advance(cleared);
  };

  return (
    <BottomSheet open={open} onClose={onClose} label={t("sheet_label")}>
      <div className={styles.progress}>
        <StatusGlyph state="needs-you" size="lg" decorative />
        <span className={styles.count}>{t("progress", { current: index + 1, total })}</span>
        {q.optional ? <Chip>{t("optional")}</Chip> : null}
      </div>
      <h2 className={styles.question}>{q.question}</h2>
      <ChoiceList label={t("options_label")} choices={choices} selected={pick.chosen} onToggle={toggle} />
      {pick.chosen.has(OTHER) ? (
        <TextInputRow
          label={t("other_label")}
          value={pick.other}
          onChange={(other) => setPicks((prev) => ({ ...prev, [index]: { ...(prev[index] ?? EMPTY), other } }))}
        />
      ) : null}
      {error ? (
        <div role="alert" className={styles.error}>
          <Chip variant="bad" icon="warning">
            {t("send_failed")}
          </Chip>
          <span>{error}</span>
        </div>
      ) : null}
      <PillRow>
        <PillButton label={t("skip")} variant="ghost" disabled={busy} onPress={skip} />
        <PillButton
          label={isLast ? t("send") : t("next")}
          variant="primary"
          disabled={busy || (current === null && !q.optional)}
          onPress={() => advance(picks)}
        />
      </PillRow>
    </BottomSheet>
  );
}
