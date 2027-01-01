import { useState } from "react";
import { useTranslation } from "react-i18next";
import {
  appChatSubmitAnswer,
  type AppChatPendingQuestion,
} from "../../services/tauri/appChat";
import { questionOptionLabel } from "../../utils/questionOption";
import { Button, Icon, LoadingLabel, Surface } from "../ui";
import styles from "./ClaudetteChat.module.css";

export function AppChatQuestionCard({
  pendingQuestion,
}: {
  pendingQuestion: AppChatPendingQuestion;
}) {
  const { t } = useTranslation("appChat");
  const { t: tChat } = useTranslation("chat");
  const [selectedByIdx, setSelectedByIdx] = useState<Record<number, number[]>>({});
  const [customByIdx, setCustomByIdx] = useState<Record<number, string>>({});
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const toggleOption = (idx: number, option: number, multiSelect: boolean) => {
    setSelectedByIdx((prev) => {
      const current = prev[idx] ?? [];
      if (multiSelect) {
        return {
          ...prev,
          [idx]: current.includes(option)
            ? current.filter((item) => item !== option)
            : [...current, option],
        };
      }
      return {
        ...prev,
        [idx]: current.includes(option) ? [] : [option],
      };
    });
  };

  const buildAnswers = (): Record<string, string> => {
    const out: Record<string, string> = {};
    pendingQuestion.questions.forEach((item, idx) => {
      const custom = (customByIdx[idx] ?? "").trim();
      const chosen = (selectedByIdx[idx] ?? []).map((option) => item.options[option].label);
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

  // Another agent's options could only imitate an id and a kind.
  const permission = typeof pendingQuestion.acp_method === "string";

  /** The option picked for a permission asked as a question, unless something was typed too. */
  const chosenOptionId = (): string | undefined => {
    const [item, ...others] = pendingQuestion.questions;
    const [option, ...more] = selectedByIdx[0] ?? [];
    if (!permission || others.length > 0 || more.length > 0 || (customByIdx[0] ?? "").trim()) return undefined;
    return option === undefined ? undefined : item?.options[option]?.optionId;
  };

  const answers = buildAnswers();
  const canSubmit = Object.keys(answers).length > 0 && !submitting;

  const handleSubmit = async () => {
    if (!canSubmit) return;
    setSubmitting(true);
    setError(null);
    try {
      const optionId = chosenOptionId();
      await (optionId === undefined
        ? appChatSubmitAnswer(pendingQuestion.tool_use_id, answers)
        : appChatSubmitAnswer(pendingQuestion.tool_use_id, answers, optionId));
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
                {item.options.map((opt, option) => {
                  const selected = chosen.includes(option);
                  return (
                    <button
                      key={option}
                      type="button"
                      className={`${styles.optionBtn} ${selected ? styles.optionBtnSelected : ""}`}
                      aria-pressed={selected}
                      onClick={() => toggleOption(idx, option, multi)}
                    >
                      <span className={styles.optionLabel}>{permission ? questionOptionLabel(tChat, opt) : opt.label}</span>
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
