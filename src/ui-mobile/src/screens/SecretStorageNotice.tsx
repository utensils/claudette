import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { BottomSheet, Card, PillButton, PillRow } from "../design";
import { useMobileClient } from "../client";
import type { SecretStorageStatus } from "../types";
import styles from "./PairScreen.module.css";

const RESET_ERRORS = {
  still_readable: "storage_error_still_readable",
  maybe_readable: "storage_error_maybe_readable",
  not_deleted: "storage_error_not_deleted",
  unfinished: "storage_error_unfinished",
  reopen: "storage_error_reopen",
} as const;

/** The string for a failed `secret_storage_reset`, which rejects with `{code}`. */
function resetError(e: unknown) {
  const code = typeof e === "object" && e !== null && "code" in e ? String(e.code) : "";
  return code in RESET_ERRORS ? RESET_ERRORS[code as keyof typeof RESET_ERRORS] : "storage_error_not_deleted";
}

/** Whether the phone's secret store opens; `null` until known. */
export function useSecretStorage() {
  const client = useMobileClient();
  const [status, setStatus] = useState<SecretStorageStatus | null>(null);
  // Goes up when the store may have changed, for callers to reload by.
  const [generation, setGeneration] = useState(0);
  const mounted = useRef(true);

  const read = useCallback(async () => {
    // Not being able to ask is a problem too, and must not take away what is
    // already on screen.
    const next = await client.command<SecretStorageStatus>("secret_storage_status").catch(() => null);
    if (!mounted.current) return;
    setStatus((prev) => next ?? (prev && prev.state !== "ready" ? prev : { state: "unavailable", reason: "no_answer" }));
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

  const reset = useCallback(
    async (maybeReadable: boolean) => {
      try {
        await client.command("secret_storage_reset", { maybeReadable });
        client.removeRelayed();
      } catch (e) {
        // Cleared all the same, so the relayed sessions are closed.
        if (["storage_error_reopen", "storage_error_unfinished"].includes(resetError(e))) client.removeRelayed();
        throw e;
      } finally {
        // Also after a failure: part of it may be done.
        await check();
      }
    },
    [check, client],
  );

  return { status, generation, check, reset };
}

interface Props {
  problem: Exclude<SecretStorageStatus, { state: "ready" }>;
  /** Clear the store. `maybeReadable`: the user was warned that it may still
   *  be recoverable. Rejects with the reason it could not. */
  onReset: (maybeReadable: boolean) => Promise<void>;
  onRetry: () => Promise<void>;
}

/**
 * Says that the saved sign-ins cannot be read, and offers the way back. When
 * they may still be fine that is another try first, and clearing them second.
 */
export function SecretStorageNotice({ problem, onReset, onRetry }: Props) {
  const { t } = useTranslation("pair");
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<ReturnType<typeof resetError> | null>(null);

  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (e) {
      setError(resetError(e));
    } finally {
      setBusy(false);
      setConfirm(false);
    }
  };

  const lost = problem.state === "lost";
  const body = lost ? "storage_lost_body" : problem.reason === "reopen" ? "storage_reopen_body" : "storage_unavailable_body";
  return (
    <Card as="section" className={styles.scan}>
      <div role="alert" className={styles.alert}>
        <h2 className={styles.sheetTitle}>{t(lost ? "storage_lost_title" : "storage_unavailable_title")}</h2>
        <span>{t(body)}</span>
        {lost && problem.machines.length > 0 ? (
          <span>{t("storage_lost_machines", { names: problem.machines.join(", ") })}</span>
        ) : null}
        {lost && problem.relay_url ? <span>{t("storage_lost_relay", { relay: problem.relay_url })}</span> : null}
      </div>
      {error ? (
        <p role="alert" className={styles.error}>
          {t(error)}
        </p>
      ) : null}
      <PillRow>
        {lost ? null : (
          <PillButton label={t("storage_retry")} variant="primary" disabled={busy} onPress={() => void run(onRetry)} />
        )}
        <PillButton
          label={t("storage_reset")}
          variant={lost ? "primary" : "ghost"}
          disabled={busy}
          onPress={() => setConfirm(true)}
        />
      </PillRow>
      <BottomSheet open={confirm} onClose={() => setConfirm(false)} label={t("storage_confirm_title")}>
        <h2 className={styles.sheetTitle}>{t("storage_confirm_title")}</h2>
        <p className={styles.hint}>{t(lost ? "storage_confirm_body" : "storage_confirm_recoverable_body")}</p>
        <PillRow>
          {/* What may still be recoverable should not go by a reflex. */}
          <PillButton label={t("storage_cancel")} variant={lost ? "ghost" : "primary"} onPress={() => setConfirm(false)} />
          <PillButton
            label={t("storage_confirm")}
            variant={lost ? "primary" : "ghost"}
            disabled={busy}
            onPress={() => void run(() => onReset(!lost))}
          />
        </PillRow>
      </BottomSheet>
    </Card>
  );
}
