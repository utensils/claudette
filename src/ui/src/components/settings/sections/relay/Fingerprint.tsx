import styles from "./RelaySettings.module.css";

/** A fingerprint (six groups of five digits), selectable for comparing. */
export function Fingerprint({ value, large = false }: { value: string; large?: boolean }) {
  return (
    <span className={large ? styles.fingerprintLarge : styles.fingerprint} data-testid="relay-fingerprint">
      {value}
    </span>
  );
}
