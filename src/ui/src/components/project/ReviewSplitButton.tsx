import { useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { ReviewLaunchArgs } from "../../stores/slices/reviewLaunchSlice";
import type { PullRequest } from "../../types/plugin";
import { Button, Icon } from "../ui";
import { ReviewOptionsPanel } from "./ReviewOptionsPanel";
import styles from "./ReviewControls.module.css";

export interface ReviewSplitButtonProps {
  repoId: string;
  pr: Pick<PullRequest, "number" | "title">;
  /** "Review", "Review again", "Review 3 new commits"… */
  label: string;
  /** What the main button asks for; the project's settings when omitted. */
  primaryArgs?: ReviewLaunchArgs;
  /** Called for a one-click review and for one started from the panel. */
  onStart: (args: ReviewLaunchArgs) => void;
}

/** "Review" with the project's settings, and an arrow for a one-off change. */
export function ReviewSplitButton({
  repoId,
  pr,
  label,
  primaryArgs,
  onStart,
}: ReviewSplitButtonProps) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const arrow = useRef<HTMLButtonElement>(null);
  const panelId = useId();

  const close = (returnFocus: boolean) => {
    setOpen(false);
    if (returnFocus) arrow.current?.focus();
  };

  return (
    <span className={styles.split}>
      <Button
        className={styles.splitMain}
        // A held Enter must not click again. Not on the wrapper: keys from the
        // portalled panel bubble to it.
        onKeyDown={(e) => {
          if (e.repeat && (e.key === "Enter" || e.key === " ")) e.preventDefault();
        }}
        icon={<Icon name="show" size={14} />}
        aria-label={t("pr_ws_button_aria", { label, number: pr.number })}
        onClick={() => onStart(primaryArgs ?? { repoId, number: pr.number })}
      >
        {label}
      </Button>
      <Button
        ref={arrow}
        className={styles.splitArrow}
        aria-label={t("pr_ws_options_aria", { number: pr.number })}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-controls={open ? panelId : undefined}
        onClick={() => setOpen((v) => !v)}
      >
        <Icon name="chevron-down" size={12} />
      </Button>
      {open && arrow.current && (
        <ReviewOptionsPanel
          id={panelId}
          repoId={repoId}
          pr={pr}
          anchor={arrow.current}
          busy={false}
          onClose={close}
          onStart={(args) => {
            setOpen(false);
            onStart(args);
          }}
        />
      )}
    </span>
  );
}
