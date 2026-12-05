import { useEffect, useRef, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Button, Surface } from "../ui";
import { notifySettingsChanged } from "./settingsChangeEvents";
import styles from "./SettingRow.module.css";

export interface SettingRowProps {
  /** Registry id; becomes `data-setting-id` so search can scroll to the row. */
  id?: string;
  /** DOM id for deep links that already point at a row. */
  anchorId?: string;
  label: ReactNode;
  description?: ReactNode;
  /** Plain-text label used for the Reset button's accessible name. */
  labelText?: string;
  /** True when the value differs from its default; shows the tag and Reset. */
  modified?: boolean;
  /** Puts the default back through the section's own setter. */
  onReset?: () => void;
  /** Stack the control under the text (wide controls such as text areas). */
  stacked?: boolean;
  children?: ReactNode;
}

/**
 * One settings row: label (body-strong), description (muted), control on the
 * right. When `modified`, a "Modified" tag and a ghost "Reset" button follow
 * the label.
 */
export function SettingRow({
  id,
  anchorId,
  label,
  description,
  labelText,
  modified = false,
  onReset,
  stacked = false,
  children,
}: SettingRowProps) {
  const { t } = useTranslation("settings");
  const first = useRef(true);
  // Tell the nav (modified counts) a value moved; skip the initial mount.
  useEffect(() => {
    if (first.current) {
      first.current = false;
      return;
    }
    notifySettingsChanged();
  }, [modified]);

  return (
    <div className={stacked ? `${styles.row} ${styles.stacked}` : styles.row} data-setting-id={id} id={anchorId}>
      <div className={styles.info}>
        <div className={styles.label}>
          <span>{label}</span>
          {modified && (
            <>
              <span className={styles.tag}>{t("row_modified")}</span>
              {onReset && (
                <Button
                  variant="ghost"
                  size="sm"
                  className={styles.reset}
                  onClick={onReset}
                  aria-label={t("row_reset_aria", { label: labelText ?? (typeof label === "string" ? label : "") })}
                >
                  {t("row_reset")}
                </Button>
              )}
            </>
          )}
        </div>
        {description && <div className={styles.description}>{description}</div>}
      </div>
      {children != null && <div className={styles.control}>{children}</div>}
    </div>
  );
}

/** Card holding rows, with a sentence-case heading above it. */
export function SettingGroup({ title, children }: { title?: ReactNode; children: ReactNode }) {
  return (
    <section className={styles.group}>
      {title && <h3 className={styles.groupTitle}>{title}</h3>}
      <Surface level={2} className={styles.card}>
        {children}
      </Surface>
    </section>
  );
}

/** Neutral on/off switch for setting rows (the accent is not spent on toggles). */
export function SettingToggle({
  checked,
  onChange,
  label,
  disabled,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  label: string;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      role="switch"
      className={styles.toggle}
      aria-checked={checked}
      aria-label={label}
      data-checked={checked}
      disabled={disabled}
      onClick={() => onChange(!checked)}
    >
      <span className={styles.knob} />
    </button>
  );
}
