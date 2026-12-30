import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { BottomSheet, Card, PillButton, PillRow } from "../design";
import { errorMessage, useMobileClient } from "../client";
import type { SecretStorageStatus } from "../types";
import styles from "./PairScreen.module.css";

/** Whether the phone's secret store opens; `null` until known. */
export function useSecretStorage() {
  const client = useMobileClient();
  const [status, setStatus] = useState<SecretStorageStatus | null>(null);
  // Goes up when the store may have changed, for callers to reload by.
  const [generation, setGeneration] = useState(0);
  const mounted = useRef(true);

  const read = useCallback(async () => {
    // Not knowing must not block pairing: a failure here is not a problem
    // with the store.
    const next = await client.command<SecretStorageStatus>("secret_storage_status").catch(() => null);
    if (mounted.current) setStatus(next);
  }, [client]);

  useEffect(() => {
    mounted.current = true;
    void read();
    return () => {
      mounted.current = false;
    };
  }, [read]);

  const check = useCallback(async () => {
    await read();
    if (mounted.current) setGeneration((n) => n + 1);
  }, [read]);

  const reset = useCallback(async () => {
    await client.command("secret_storage_reset");
    client.removeRelayed();
    await check();
  }, [check, client]);

  return { status, generation, check, reset };
}

interface Props {
  problem: Exclude<SecretStorageStatus, { state: "ready" }>;
  /** Clear what can no longer be read. Rejects with the reason it could not. */
  onReset: () => Promise<void>;
  onRetry: () => Promise<void>;
}

/** Says that the saved sign-ins cannot be read, and offers the way back. */
export function SecretStorageNotice({ problem, onReset, onRetry }: Props) {
  const { t } = useTranslation("pair");
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
      setConfirm(false);
    }
  };

  const lost = problem.state === "lost";
  return (
    <Card as="section" className={styles.scan}>
      <div role="alert" className={styles.alert}>
        <h2 className={styles.sheetTitle}>{t(lost ? "storage_lost_title" : "storage_unavailable_title")}</h2>
        <span>{t(lost ? "storage_lost_body" : "storage_unavailable_body")}</span>
        {lost && problem.machines.length > 0 ? (
          <span>{t("storage_lost_machines", { names: problem.machines.join(", ") })}</span>
        ) : null}
        {lost && problem.relay_url ? <span>{t("storage_lost_relay", { relay: problem.relay_url })}</span> : null}
        {problem.state === "unavailable" ? <span>{problem.message}</span> : null}
      </div>
      {error ? (
        <p role="alert" className={styles.error}>
          {error}
        </p>
      ) : null}
      <PillRow>
        {lost ? (
          <PillButton
            label={t("storage_reset")}
            variant="primary"
            disabled={busy}
            onPress={() => setConfirm(true)}
          />
        ) : (
          <PillButton
            label={t("storage_retry")}
            variant="primary"
            disabled={busy}
            onPress={() => void run(onRetry)}
          />
        )}
      </PillRow>
      <BottomSheet open={confirm} onClose={() => setConfirm(false)} label={t("storage_confirm_title")}>
        <h2 className={styles.sheetTitle}>{t("storage_confirm_title")}</h2>
        <p className={styles.hint}>{t("storage_confirm_body")}</p>
        <PillRow>
          <PillButton label={t("storage_cancel")} variant="ghost" onPress={() => setConfirm(false)} />
          <PillButton
            label={t("storage_confirm")}
            variant="primary"
            disabled={busy}
            onPress={() => void run(onReset)}
          />
        </PillRow>
      </BottomSheet>
    </Card>
  );
}
