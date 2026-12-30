import { useState } from "react";
import { useTranslation } from "react-i18next";
import {
  appChatSubmitAnswer,
  type AppChatPendingQuestion,
} from "../../services/tauri/appChat";
import { Button, Icon, LoadingLabel, Surface } from "../ui";
import styles from "./ClaudetteChat.module.css";

export function AppChatQuestionCard({
  pendingQuestion,
}: {
  pendingQuestion: AppChatPendingQuestion;
}) {
  const { t } = useTranslation("appChat");
  const [selectedByIdx, setSelectedByIdx] = useState<Record<number, string[]>>({});
  const [customByIdx, setCustomByIdx] = useState<Record<number, string>>({});
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const toggleOption = (idx: number, label: string, multiSelect: boolean) => {
    setSelectedByIdx((prev) => {
      const current = prev[idx] ?? [];
      if (multiSelect) {
        return {
          ...prev,
          [idx]: current.includes(label)
            ? current.filter((item) => item !== label)
            : [...current, label],
        };
      }
      return {
        ...prev,
        [idx]: current.includes(label) ? [] : [label],
      };
    });
  };

  const buildAnswers = (): Record<string, string> => {
    const out: Record<string, string> = {};
    pendingQuestion.questions.forEach((item, idx) => {
      const custom = (customByIdx[idx] ?? "").trim();
      const chosen = selectedByIdx[idx] ?? [];
      const combined = custom
        ? chosen.length > 0
          ? `${chosen.join(", ")}; ${custom}`
          : custom
        : chosen.join(", ");
      if (combined) {
        out[item.question] = combined;
      }
    });
    return out;
  };

  const answers = buildAnswers();
  const canSubmit = Object.keys(answers).length > 0 && !submitting;

  const handleSubmit = async () => {
    if (!canSubmit) return;
    setSubmitting(true);
    setError(null);
    try {
      await appChatSubmitAnswer(pendingQuestion.tool_use_id, answers);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <Surface level={2} className={styles.questionCard} data-testid="app-chat-question-card">
      {pendingQuestion.questions.map((item, idx) => {
        const chosen = selectedByIdx[idx] ?? [];
        const multi = Boolean(item.multiSelect);
        return (
          <div key={`${idx}-${item.question}`} className={styles.questionItem}>
            {item.header && <span className={styles.questionHeader}>{item.header}</span>}
            <p className={styles.questionPrompt}>{item.question}</p>
            {item.options.length > 0 && (
              <div className={styles.questionOptions}>
                {item.options.map((opt) => {
                  const selected = chosen.includes(opt.label);
                  return (
                    <button
                      key={opt.label}
                      type="button"
                      className={`${styles.optionBtn} ${selected ? styles.optionBtnSelected : ""}`}
                      aria-pressed={selected}
                      onClick={() => toggleOption(idx, opt.label, multi)}
                    >
                      <span className={styles.optionLabel}>{opt.label}</span>
                      {opt.description && (
                        <span className={styles.optionDesc}>{opt.description}</span>
                      )}
                    </button>
                  );
                })}
              </div>
            )}
            <input
              type="text"
              className={styles.customAnswerInput}
              placeholder={t("question_custom_placeholder")}
              value={customByIdx[idx] ?? ""}
              onChange={(e) =>
                setCustomByIdx((prev) => ({ ...prev, [idx]: e.target.value }))
              }
            />
          </div>
        );
      })}

      {error && (
        <div className={styles.errorBanner} role="alert">
          <Icon name="warning" size={14} />
          <span>{error}</span>
        </div>
      )}

      <div className={styles.proposalActions}>
        <Button
          variant="primary"
          size="sm"
          disabled={!canSubmit}
          onClick={() => void handleSubmit()}
        >
          {submitting ? <LoadingLabel label={t("question_submitting")} /> : t("question_submit")}
        </Button>
      </div>
    </Surface>
  );
}
