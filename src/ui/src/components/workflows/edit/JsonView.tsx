import { useId } from "react";
import { useTranslation } from "react-i18next";
import { revealHidden } from "../../../utils/revealInvisible";
import { Button, Icon } from "../../ui";
import type { JsonProblem } from "./json";
import styles from "./Editor.module.css";

interface JsonViewProps {
  text: string;
  problem: JsonProblem | null;
  /** While a save runs, nothing may change under it. */
  readOnly: boolean;
  onChange: (text: string) => void;
  /** Throw away what was typed and go back to the last version that read. */
  onDiscard: () => void;
}

/** Where a problem in the text is, as far as that can be told. */
export function JsonView({ text, problem, readOnly, onChange, onDiscard }: JsonViewProps) {
  const { t } = useTranslation("workflows");
  const id = useId();
  const reason = () => {
    if (!problem) return "";
    const line = problem.line;
    if (problem.kind === "syntax") {
      const detail = revealHidden(problem.detail);
      return line ? t("editor.json_syntax_line", { line, detail }) : t("editor.json_syntax", { detail });
    }
    if (problem.step !== null) {
      const step = revealHidden(problem.step);
      return line ? t("editor.json_step_line", { line, step }) : t("editor.json_step", { step });
    }
    if (problem.field !== null) {
      const field = problem.field;
      return line ? t("editor.json_field_line", { line, field }) : t("editor.json_field", { field });
    }
    return t("editor.json_shape");
  };
  return (
    <div className={styles.field}>
      <label className={styles.label} htmlFor={id}>
        {t("json_title")}
      </label>
      <textarea
        id={id}
        className={styles.json}
        data-field="workflow.json"
        spellCheck={false}
        aria-invalid={!!problem}
        value={text}
        readOnly={readOnly}
        onChange={(e) => onChange(e.target.value)}
      />
      {problem && (
        <>
          <p role="alert" className={styles.problem}>
            <Icon name="warning" size={14} />
            <span>{reason()}</span>
          </p>
          <div>
            <Button size="sm" data-field="workflow.json.discard" disabled={readOnly} onClick={onDiscard}>
              {t("editor.json_discard")}
            </Button>
          </div>
        </>
      )}
    </div>
  );
}
