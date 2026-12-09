import { useTranslation } from "react-i18next";
import { cx } from "./cx";
import { Icon, type IconName } from "./Icon";
import styles from "./TabBar.module.css";

export interface TabBarItem<T extends string> {
  id: T;
  label: string;
  icon: IconName;
  /** A count of things waiting; 0 or undefined shows nothing. */
  badge?: number;
}

export interface TabBarProps<T extends string> {
  /** Names the bar for assistive tech ("Main tabs"). Required. */
  label: string;
  items: readonly TabBarItem<T>[];
  value: T;
  onChange: (id: T) => void;
  className?: string;
}

/** The bottom tab bar. Its bottom padding clears the home indicator. */
export function TabBar<T extends string>({ label, items, value, onChange, className }: TabBarProps<T>) {
  const { t } = useTranslation("common");
  return (
    <div role="tablist" aria-label={label} className={cx(styles.bar, className)}>
      {items.map((item) => {
        const selected = item.id === value;
        const badge = item.badge && item.badge > 0 ? item.badge : 0;
        return (
          <button
            key={item.id}
            type="button"
            role="tab"
            aria-selected={selected}
            aria-label={badge ? `${item.label}, ${t("tab_badge", { count: badge })}` : item.label}
            className={cx(styles.tab, selected && styles.on)}
            onClick={() => onChange(item.id)}
          >
            <span className={styles.iconWrap}>
              <Icon name={item.icon} size={22} />
              {badge ? (
                <span className={styles.badge} aria-hidden="true">
                  {badge > 99 ? "99+" : badge}
                </span>
              ) : null}
            </span>
            <span className={styles.text} aria-hidden="true">
              {item.label}
            </span>
          </button>
        );
      })}
    </div>
  );
}
