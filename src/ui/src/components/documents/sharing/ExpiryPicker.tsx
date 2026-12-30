import { useTranslation } from "react-i18next";
import { SegmentedControl } from "../../ui";
import { expiryDays } from "./shareModel";
import styles from "./Sharing.module.css";

const KEEP = "keep";

/** One of `choices` (seconds), shown in days, with an optional first
 *  option that keeps the current expiry (an update). */
export function ExpiryPicker({
  label,
  hint,
  choices,
  value,
  onChange,
  keep,
  disabled,
}: {
  label: string;
  hint: string;
  choices: number[];
  value: number;
  onChange: (seconds: number) => void;
  keep?: { label: string; selected: boolean; onSelect: () => void };
  disabled?: boolean;
}) {
  const { t } = useTranslation("documents");
  return (
    <div className={styles.section}>
      <span className={styles.sectionTitle}>{label}</span>
      <SegmentedControl<string>
        aria-label={label}
        size="sm"
        value={keep?.selected ? KEEP : String(value)}
        onChange={(v) => (v === KEEP ? keep?.onSelect() : onChange(Number(v)))}
        options={[
          ...(keep ? [{ value: KEEP, label: keep.label, disabled }] : []),
          ...choices.map((s) => ({
            value: String(s),
            label: t("share.expiry_days", { count: expiryDays(s) }),
            disabled,
          })),
        ]}
      />
      <span className={styles.hint}>{hint}</span>
    </div>
  );
}
