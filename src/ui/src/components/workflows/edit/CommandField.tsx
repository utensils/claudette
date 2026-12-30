import { useTranslation } from "react-i18next";
import { Button, Icon } from "../../ui";
import { keepLineEndings } from "./jsonText";
import styles from "./Editor.module.css";

/** A command as its parts, so that an argument with spaces stays one. */
export function CommandField({ run, onChange }: { run: string[]; onChange: (run: string[], key: string | null) => void }) {
  const { t } = useTranslation("workflows");
  const parts = run.length > 0 ? run : [""];
  return (
    <div className={styles.field}>
      <span className={styles.label}>{t("editor.command")}</span>
      {parts.map((part, i) => {
        const label = i === 0 ? t("editor.program") : t("editor.argument", { number: i });
        return (
          // The parts have no identity but their place.
          <div key={i} className={styles.line}>
            <textarea
              className={`${styles.input} ${styles.mono}`}
              data-field="step.run"
              aria-label={label}
              rows={1}
              spellCheck={false}
              value={part}
              onChange={(e) => {
                const typed = keepLineEndings(part, e.target.value);
                onChange(parts.map((p, j) => (j === i ? typed : p)), `run:${i}`);
              }}
            />
            {parts.length > 1 && (
              <Button
                size="sm"
                variant="ghost"
                aria-label={t("editor.remove_argument", { name: label })}
                onClick={() => onChange(parts.filter((_, j) => j !== i), null)}
              >
                <Icon name="close" size={12} />
              </Button>
            )}
          </div>
        );
      })}
      <Button size="sm" variant="ghost" data-field="step.run.add" onClick={() => onChange([...parts, ""], null)}>
        <Icon name="add" size={14} />
        <span>{t("editor.add_argument")}</span>
      </Button>
      <p className={styles.hint}>{t("editor.command_hint")}</p>
    </div>
  );
}
