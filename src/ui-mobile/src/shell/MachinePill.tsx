import { useTranslation } from "react-i18next";
import { Icon } from "../design";
import { useConnectionStatus } from "../client";
import styles from "./MachinePill.module.css";

export interface MachinePillProps {
  machine: { id: string; name: string };
  /** Leave this machine for the Pair screen, where another can be chosen. */
  onPress: () => void;
}

/** Link state to its dot colour class; the dot is decoration, the state is also spoken. */
const DOT: Record<string, string> = {
  connected: styles.ok,
  connecting: styles.warn,
  reconnecting: styles.warn,
  offline: styles.dim,
  auth_failed: styles.bad,
  ended: styles.dim,
};

/**
 * The machine switcher in the nav bar: a status dot, the machine's name and a
 * chevron. Its accessible name says what it does and the link state, not just
 * the machine's name.
 */
export function MachinePill({ machine, onPress }: MachinePillProps) {
  const { t } = useTranslation("shell");
  const status = useConnectionStatus(machine.id);
  const state = status?.state ?? "connecting";
  return (
    <button
      type="button"
      className={styles.pill}
      aria-label={t("machine_pill", { name: machine.name, status: t(`banner_state_${state}`) })}
      onClick={onPress}
    >
      <span className={`${styles.dot} ${DOT[state] ?? styles.dim}`} aria-hidden="true" />
      <span className={styles.name}>{machine.name}</span>
      <Icon name="chevron-right" size={14} />
    </button>
  );
}
