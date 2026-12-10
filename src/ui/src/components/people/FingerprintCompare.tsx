import { useState } from "react";
import { useTranslation } from "react-i18next";
import { relayCompareFingerprint } from "../../services/tauri";
import { Button } from "../ui";
import { relayErrorText, toRelayUiError } from "../relay/relayModel";
import styles from "./People.module.css";

/** Optional out-of-band comparison (D66): the user types the fingerprint
 *  the person read out; a match records the pin as "compared". */
export function FingerprintCompare({
  accountId,
  onMatch,
}: {
  accountId: string;
  /** Called after a match is recorded, for a view that shows trust. */
  onMatch?: () => void;
}) {
  const { t } = useTranslation("sidebar");
  const { t: tSettings } = useTranslation("settings");
  const [typed, setTyped] = useState("");
  const [result, setResult] = useState<"match" | "mismatch" | null>(null);
  const [error, setError] = useState<string | null>(null);

  const compare = async () => {
    setError(null);
    try {
      const matches = await relayCompareFingerprint(accountId, typed);
      setResult(matches ? "match" : "mismatch");
      if (matches) onMatch?.();
    } catch (e) {
      setError(relayErrorText(tSettings, toRelayUiError(e)));
    }
  };

  return (
    <div className={styles.inline}>
      <input
        className={styles.input}
        value={typed}
        onChange={(e) => {
          setTyped(e.target.value);
          setResult(null);
        }}
        aria-label={t("people_compare_label")}
        placeholder={t("people_compare_placeholder")}
        autoComplete="off"
        spellCheck={false}
      />
      <Button size="sm" variant="ghost" disabled={!typed.trim()} onClick={() => void compare()}>
        {t("people_compare")}
      </Button>
      {result === "match" && <span className={styles.hint}>{t("people_compare_match")}</span>}
      {result === "mismatch" && <span className={styles.error}>{t("people_compare_mismatch")}</span>}
      {error && <span className={styles.error}>{error}</span>}
    </div>
  );
}
