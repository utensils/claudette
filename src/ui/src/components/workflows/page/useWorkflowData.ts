import { useCallback, useEffect, useRef, useState } from "react";
import { listBots, listWorkflowDefinitions } from "../../../services/tauri";
import type { BotList } from "../../../types/bots";
import type { WorkflowList } from "../../../types/workflowDefinitions";
import { factoryErrorMessage } from "../../../utils/factoryError";

export interface WorkflowData {
  /** Null until this repository's list has been read. */
  list: WorkflowList | null;
  /** The bots in effect for it; null while unknown. */
  bots: BotList | null;
  /** Why they could not be read at all. */
  botsError: string | null;
  error: string | null;
  setError: (error: string | null) => void;
  reload: () => Promise<void>;
}

/** The workflows and bots as seen from one repository. */
export function useWorkflowData(repositoryId: string | null): WorkflowData {
  const [list, setList] = useState<{ repositoryId: string | null; value: WorkflowList } | null>(null);
  const [bots, setBots] = useState<{ repositoryId: string | null; value: BotList } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [botsError, setBotsError] = useState<string | null>(null);
  // Only the newest read may land.
  const latest = useRef(0);

  const reload = useCallback(async () => {
    const mine = ++latest.current;
    // Bots only add warnings, so their failure must not hide the workflows.
    const readBots = listBots(repositoryId).then(
      (value) => {
        if (latest.current !== mine) return;
        setBots({ repositoryId, value });
        setBotsError(null);
      },
      (err) => {
        if (latest.current !== mine) return;
        setBots(null);
        setBotsError(factoryErrorMessage(err));
      },
    );
    try {
      const value = await listWorkflowDefinitions(repositoryId);
      if (latest.current === mine) {
        setList({ repositoryId, value });
        setError(null);
      }
    } catch (err) {
      if (latest.current === mine) setError(factoryErrorMessage(err));
    }
    await readBots;
  }, [repositoryId]);

  useEffect(() => {
    void reload();
    return () => {
      latest.current += 1;
    };
  }, [reload]);

  return {
    list: list?.repositoryId === repositoryId ? list.value : null,
    bots: bots?.repositoryId === repositoryId ? bots.value : null,
    botsError,
    error,
    setError,
    reload,
  };
}
