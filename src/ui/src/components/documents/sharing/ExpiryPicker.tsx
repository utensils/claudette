import { useTranslation } from "react-i18next";
import { SegmentedControl } from "../../ui";
import { expiryDays } from "./shareModel";
import styles from "./Sharing.module.css";

/** One of `choices` (seconds), shown in days. */
export function ExpiryPicker({
  label,
  hint,
  choices,
  value,
  onChange,
  disabled,
}: {
  label: string;
  hint: string;
  choices: number[];
  value: number;
  onChange: (seconds: number) => void;
  disabled?: boolean;
}) {
  const { t } = useTranslation("documents");
  return (
    <div className={styles.section}>
      <span className={styles.sectionTitle}>{label}</span>
      <SegmentedControl<string>
        aria-label={label}
        size="sm"
        value={String(value)}
        onChange={(v) => onChange(Number(v))}
        options={choices.map((s) => ({
          value: String(s),
          label: t("share.expiry_days", { count: expiryDays(s) }),
          disabled,
        }))}
      />
      <span className={styles.hint}>{hint}</span>
    </div>
  );
}
