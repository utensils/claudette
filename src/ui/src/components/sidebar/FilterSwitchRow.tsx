import { useId } from "react";
import { Switch } from "../ui";
import styles from "./Sidebar.module.css";

interface FilterSwitchRowProps {
  label: string;
  checked: boolean;
  onChange: (next: boolean) => void;
}

/**
 * A workspace-filter option: label on the left, switch on the right. The
 * <label> names the switch and clicking it toggles, like the whole row of
 * a checkbox did.
 */
export function FilterSwitchRow({ label, checked, onChange }: FilterSwitchRowProps) {
  const id = useId();
  return (
    <div className={`${styles.filterRow} ${styles.filterSwitchRow}`}>
      <label htmlFor={id} className={styles.filterSwitchLabel}>
        {label}
      </label>
      <Switch id={id} checked={checked} onChange={onChange} />
    </div>
  );
}
