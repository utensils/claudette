import { useId, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { describeFactoryReviewLoop } from "../../../services/tauri";
import { factoryErrorMessage } from "../../../utils/factoryError";
import type { DescribedReviewLoop, DescribeQuestion } from "../../../types/factoryRecipe";
import type { Model } from "../../chat/modelRegistry";
import { Button, Icon, SegmentedControl } from "../../ui";
import { recipeIssueText } from "./recipeIssueText";
import { answerQuestions, describeCatalog, isWarningIssue, setupFromPatch, type ReviewSetup } from "./recipeModel";
import editorStyles from "./RecipeEditor.module.css";
import styles from "./ReviewLoop.module.css";

interface DescribeItProps {
  registry: readonly Model[];
  repositoryId: string | null;
  /** Put the result into the recipe draft. Nothing is saved here. */
  onApply: (setup: ReviewSetup) => void;
  disabled?: boolean;
}

/** The label of a question option, for the options core's reader offers. */
function optionLabel(question: DescribeQuestion, option: string, t: (key: string) => string): string {
  switch (question.field) {
    case "then":
      return t(`then.${option}`);
    case "rereview":
      return t(`rereview.${option}`);
    case "blocking":
      return option === "P0,P1" ? t("blocking.p0p1") : option === "P0,P1,P2,P3" ? t("blocking.any") : option;
    default:
      return option;
  }
}

/**
 * "Describe it": a sentence in, the structured review out. "Read it" asks core
 * to read the sentence (no model, nothing saved) and shows what it understood,
 * what the sentence left open (answerable, the default preselected) and what
 * was added from the project's own review rules. "Apply" folds the result into
 * the draft through the same function the structured controls use.
 */
export function DescribeIt({ registry, repositoryId, onApply, disabled = false }: DescribeItProps) {
  const { t } = useTranslation("factoryLoop");
  const { t: tFactory } = useTranslation("factory");
  const id = useId();
  const [text, setText] = useState("");
  const [result, setResult] = useState<{ text: string; described: DescribedReviewLoop } | null>(null);
  const [answers, setAnswers] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [applied, setApplied] = useState(false);
  // Bumped by every read and every edit of the text: an answer for an older one is dropped.
  const latest = useRef(0);
  const catalog = useMemo(() => describeCatalog(registry), [registry]);
  const tl = t as (key: string) => string;

  const read = async () => {
    const asked = text.trim();
    if (asked === "") return;
    const mine = ++latest.current;
    setBusy(true);
    setError(null);
    setApplied(false);
    try {
      const described = await describeFactoryReviewLoop(asked, catalog, repositoryId);
      if (mine !== latest.current) return;
      setResult({ text: asked, described });
      setAnswers(Object.fromEntries(described.open_questions.map((q) => [q.field, q.default])));
    } catch (err) {
      if (mine !== latest.current) return;
      setResult(null);
      setError(factoryErrorMessage(err));
    } finally {
      if (mine === latest.current) setBusy(false);
    }
  };

  const described = result?.described ?? null;
  const patch = described?.patch ?? null;
  const blocked = described ? described.issues.filter((i) => !isWarningIssue(i)) : [];
  const warned = described ? described.issues.filter(isWarningIssue) : [];

  const apply = () => {
    if (!patch) return;
    onApply(setupFromPatch(answerQuestions(patch, answers)));
    setResult(null);
    setApplied(true);
  };

  return (
    <section className={styles.describe} aria-labelledby={`${id}-title`} data-field="review.describe">
      <h4 className={styles.title} id={`${id}-title`}>
        {t("describe.title")}
      </h4>
      <label className={styles.label} htmlFor={`${id}-text`}>
        {t("describe.label")}
      </label>
      <textarea
        id={`${id}-text`}
        className={editorStyles.textarea}
        data-field="review.describe.text"
        rows={4}
        value={text}
        placeholder={t("describe.placeholder")}
        disabled={disabled}
        onChange={(e) => {
          latest.current += 1;
          setBusy(false);
          setError(null);
          setText(e.target.value);
          setResult(null);
          setApplied(false);
        }}
      />
      <div className={styles.actions}>
        <Button
          variant="primary"
          size="sm"
          data-field="review.describe.read"
          disabled={disabled || busy || text.trim() === ""}
          onClick={() => void read()}
        >
          {busy ? t("describe.reading") : t("describe.read")}
        </Button>
        <span className={styles.note}>{t("describe.hint")}</span>
      </div>
      {error && (
        <p className={styles.error} role="alert" data-field="review.describe.error">
          {t("describe.error", { message: error })}
        </p>
      )}
      {applied && (
        <p className={styles.note} role="status" data-field="review.describe.applied">
          {t("describe.applied")}
        </p>
      )}

      {described && (
        <div className={styles.result} data-field="review.describe.result">
          {described.understood.length > 0 && (
            <>
              <span className={styles.label}>{t("describe.read_as")}</span>
              <ul className={styles.readAs}>
                {described.understood.map((line) => (
                  <li key={`${line.topic}:${line.text}`} className={styles.line} data-field="review.describe.understood">
                    <Icon name="check" size={14} />
                    <span>{line.text}</span>
                  </li>
                ))}
              </ul>
            </>
          )}
          {described.open_questions.map((q) => (
            <div key={q.field} className={styles.question} data-field={`review.describe.question.${q.field}`}>
              <span className={styles.label} id={`${id}-q-${q.field}`}>
                {q.text}
              </span>
              {q.options.length > 0 && (
                <SegmentedControl
                  size="sm"
                  aria-labelledby={`${id}-q-${q.field}`}
                  value={answers[q.field] ?? q.default}
                  onChange={(value) => setAnswers((a) => ({ ...a, [q.field]: value }))}
                  options={q.options.map((o) => ({ value: o, label: optionLabel(q, o, tl) }))}
                />
              )}
            </div>
          ))}
          {described.added.length > 0 && (
            <ul className={styles.readAs}>
              {described.added.map((line) => (
                <li key={`${line.topic}:${line.text}`} className={styles.lineAdded} data-field="review.describe.added">
                  <Icon name="warning" size={14} />
                  <span>
                    <span className={styles.label}>{t("describe.added")}: </span>
                    {line.text}
                  </span>
                </li>
              ))}
            </ul>
          )}
          {blocked.map((issue, i) => (
            <p key={`b${i}`} className={styles.error} role="alert" data-field="review.describe.issue">
              {recipeIssueText(issue, tFactory, t)}
            </p>
          ))}
          {warned.map((issue, i) => (
            <p key={`w${i}`} className={styles.warn} role="status" data-field="review.describe.warning">
              {recipeIssueText(issue, tFactory, t)}
            </p>
          ))}
          <div className={styles.actions}>
            <Button
              variant="secondary"
              size="sm"
              data-field="review.describe.apply"
              disabled={disabled || !patch}
              onClick={apply}
            >
              {t("describe.apply")}
            </Button>
            {!patch && <span className={styles.note}>{t("describe.no_patch")}</span>}
          </div>
        </div>
      )}
    </section>
  );
}
