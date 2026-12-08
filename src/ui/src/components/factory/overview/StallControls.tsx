import { useRef, useState } from "react";
import { Button } from "../../ui";
import { nudgeFactoryRun, resumeFactoryRun, stopFactoryRun } from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import { factoryErrorMessage } from "../../../utils/factoryError";
import type { StallInfo } from "../../../types/factory";
import { openSession } from "./overviewActions";
import { stallRunId } from "./overviewModel";
import { useOverviewFormat } from "./useOverviewFormat";
import styles from "./FactoryOverview.module.css";

interface StallControlsProps {
  factoryId: string;
  stall: StallInfo;
  /** The run to nudge or stop when the stall names none. */
  runId: string | null;
  workspaceId: string | null;
  sessionId: string | null;
  /** Re-read the overview after a command. */
  onDone: () => void;
}

/**
 * A stall's actions, in the order the backend gave (the first is the
 * suggestion). Nudge is there only when the stall lists it, which it does
 * only for a run whose session can be steered. A refused command shows the
 * backend's own message. Stop asks first.
 */
export function StallControls({ factoryId, stall, runId, workspaceId, sessionId, onDone }: StallControlsProps) {
  const { t } = useOverviewFormat();
  const [busy, setBusy] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const inFlight = useRef(false);
  const targetRun = stallRunId(stall, runId);

  const run = async (work: () => Promise<unknown>) => {
    if (inFlight.current) return;
    inFlight.current = true;
    setBusy(true);
    setError(null);
    setNote(null);
    try {
      await work();
      await useAppStore.getState().handleFactoryUpdated({ factory_id: factoryId });
      onDone();
    } catch (err) {
      setError(factoryErrorMessage(err));
    } finally {
      inFlight.current = false;
      setBusy(false);
      setConfirming(false);
    }
  };

  const nudge = () => {
    if (!targetRun) return;
    void run(async () => {
      const res = await nudgeFactoryRun(targetRun);
      if (!res.sent) setNote(t("stall.already_nudged"));
    });
  };

  const open = () => {
    const ok = openSession(
      stall.detail.workspace_id ?? workspaceId,
      stall.detail.session_id ?? sessionId,
    );
    if (!ok) setError(t("stall.no_session"));
  };

  const resumeId = stall.detail.resume_run_id;

  return (
    <div className={styles.stallActions}>
      {stall.actions.map((action) => {
        if (action === "nudge") {
          return targetRun ? (
            <Button key={action} size="sm" disabled={busy} onClick={nudge}>
              {t("stall.nudge")}
            </Button>
          ) : null;
        }
        if (action === "open_session") {
          return (
            <Button key={action} size="sm" onClick={open}>
              {t("stall.open_session")}
            </Button>
          );
        }
        if (action === "stop") {
          if (!targetRun) return null;
          return confirming ? (
            <span key={action} className={styles.confirm} role="group" aria-label={t("stall.stop_confirm")}>
              <span>{t("stall.stop_confirm")}</span>
              <Button
                size="sm"
                variant="destructive"
                disabled={busy}
                onClick={() => void run(() => stopFactoryRun(targetRun))}
              >
                {t("stall.stop_yes")}
              </Button>
              <Button size="sm" variant="ghost" disabled={busy} onClick={() => setConfirming(false)}>
                {t("common.cancel")}
              </Button>
            </span>
          ) : (
            <Button key={action} size="sm" disabled={busy} onClick={() => setConfirming(true)}>
              {t("stall.stop")}
            </Button>
          );
        }
        if (action === "resume") {
          return resumeId ? (
            <Button key={action} size="sm" disabled={busy} onClick={() => void run(() => resumeFactoryRun(resumeId))}>
              {t("stall.resume")}
            </Button>
          ) : null;
        }
        // No command behind it: say what the backend suggests.
        return (
          <span key={action} className={styles.suggest}>
            {t(`stall.suggest_${action}`)}
          </span>
        );
      })}
      {note && <span className={styles.suggest}>{note}</span>}
      {error && (
        <span className={styles.errorText} role="alert">
          {error}
        </span>
      )}
    </div>
  );
}
