import { useId } from "react";
import { useTranslation } from "react-i18next";
import type { BotPermission } from "../../../types/bots";
import { FieldMessage } from "./FieldMessage";
import styles from "./Bots.module.css";

interface BotAccessFieldProps {
  legend: string;
  hint?: string;
  levels: readonly BotPermission[];
  value: BotPermission;
  onChange: (next: BotPermission) => void;
  /** Whether `value` has to be confirmed (`needsConfirmation`). */
  mustConfirm: boolean;
  confirmed: boolean;
  onConfirm: (confirmed: boolean) => void;
  error: string | null;
}

/**
 * What a bot may do, each level with what it means. A level that can change
 * files needs a separate confirmation, so it is never one stray click or
 * arrow key away.
 */
export function BotAccessField({
  legend,
  hint,
  levels,
  value,
  onChange,
  mustConfirm,
  confirmed,
  onConfirm,
  error,
}: BotAccessFieldProps) {
  const { t } = useTranslation("settings");
  const id = useId();
  return (
    <fieldset className={styles.fieldset} data-field="access" aria-describedby={hint ? `${id}-hint` : undefined}>
      <legend className={styles.label}>{legend}</legend>
      {hint && (
        <p id={`${id}-hint`} className={styles.hint}>
          {hint}
        </p>
      )}
      {levels.map((level) => (
        <label key={level} className={styles.choice}>
          <input
            type="radio"
            name={`${id}-level`}
            value={level}
            checked={value === level}
            aria-describedby={`${id}-${level}`}
            onChange={() => onChange(level)}
          />
          <span>
            <span className={styles.choiceName}>{t(`bots_access_${level}`)}</span>
            <span id={`${id}-${level}`} className={styles.choiceText}>
              {t(`bots_access_${level}_desc`)}
            </span>
          </span>
        </label>
      ))}
      {mustConfirm && (value === "standard" || value === "full") && (
        <div className={styles.confirm}>
          <p id={`${id}-why`} className={styles.confirmText}>
            {t(`bots_access_${value}_risk`)}
          </p>
          <label className={styles.choice}>
            <input
              type="checkbox"
              data-field="access.confirm"
              checked={confirmed}
              aria-invalid={error !== null}
              aria-describedby={error ? `${id}-why ${id}-error` : `${id}-why`}
              onChange={(e) => onConfirm(e.target.checked)}
            />
            <span className={styles.choiceName}>
              {t("bots_access_confirm", { level: t(`bots_access_${value}`) })}
            </span>
          </label>
          <FieldMessage id={`${id}-error`} text={error} />
        </div>
      )}
    </fieldset>
  );
}
