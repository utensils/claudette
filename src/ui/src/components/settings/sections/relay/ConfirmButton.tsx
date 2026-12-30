import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Button, type ButtonVariant } from "../../../ui";
import styles from "./RelaySettings.module.css";

/** A button that asks `question` inline before running `onConfirm`. */
export function ConfirmButton({
  label,
  question,
  onConfirm,
  disabled,
  blockedReasonId,
  variant = "ghost",
  askFirst = false,
}: {
  label: string;
  question: string;
  onConfirm: () => void;
  disabled?: boolean;
  /** Set when the action is unavailable, to the id of the text saying why.
   *  The button stays focusable (`aria-disabled`) so the reason is announced. */
  blockedReasonId?: string;
  variant?: ButtonVariant;
  /** Open with the question already showing (remount to reopen). */
  askFirst?: boolean;
}) {
  const { t } = useTranslation("settings");
  const [asking, setAsking] = useState(askFirst);
  const blocked = blockedReasonId !== undefined;
  if (!asking) {
    return (
      <Button
        size="sm"
        variant={variant}
        disabled={!blocked && disabled}
        aria-disabled={blocked || undefined}
        aria-describedby={blockedReasonId}
        className={blocked ? styles.blocked : undefined}
        onClick={() => {
          if (!blocked) setAsking(true);
        }}
      >
        {label}
      </Button>
    );
  }
  return (
    <span className={styles.inline} role="group" aria-label={question}>
      <span className={styles.hint}>{question}</span>
      <Button size="sm" variant="ghost" onClick={() => setAsking(false)}>
        {t("relay_cancel")}
      </Button>
      <Button
        size="sm"
        variant="destructive"
        disabled={disabled || blocked}
        onClick={() => {
          setAsking(false);
          onConfirm();
        }}
      >
        {label}
      </Button>
    </span>
  );
}
