import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { cx } from "./cx";
import { IconButton } from "./IconButton";
import styles from "./NavBar.module.css";

export interface NavBarProps {
  /** `large` is a left-aligned screen title; `compact` is a centred title with back. */
  variant?: "large" | "compact";
  title: string;
  /** A second line under a compact title ("seed-shop - fix/webhook-sig"). */
  subtitle?: string;
  /** Shows a back button when given. */
  onBack?: () => void;
  /** Overrides the localized "Back" name when the destination is worth naming. */
  backLabel?: string;
  /** Right side: IconButtons or a text action. Each must be a 44pt target. */
  trailing?: ReactNode;
  className?: string;
}

/** The top bar. Its top padding clears the status bar and Dynamic Island. */
export function NavBar({
  variant = "large",
  title,
  subtitle,
  onBack,
  backLabel,
  trailing,
  className,
}: NavBarProps) {
  const { t } = useTranslation("common");
  const back = onBack ? (
    <IconButton icon="chevron-left" variant="plain" label={backLabel ?? t("back")} onPress={onBack} />
  ) : null;

  if (variant === "compact") {
    return (
      <header className={cx(styles.bar, styles.compact, className)}>
        <div className={styles.side}>{back}</div>
        <div className={styles.center}>
          <h1 className={styles.compactTitle}>{title}</h1>
          {subtitle ? <p className={styles.subtitle}>{subtitle}</p> : null}
        </div>
        <div className={cx(styles.side, styles.end)}>{trailing}</div>
      </header>
    );
  }
  return (
    <header className={cx(styles.bar, styles.large, className)}>
      {back}
      <h1 className={styles.largeTitle}>{title}</h1>
      {trailing ? <div className={styles.trailing}>{trailing}</div> : null}
    </header>
  );
}
