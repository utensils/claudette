import { useRef, useState, type FormEvent } from "react";
import { completeFactoryOwnerAction, requestFactoryTaskChanges } from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import { factoryErrorMessage } from "../../../utils/factoryError";
import type { FactoryTask, NeedItem } from "../../../types/factory";
import { openSession, workspaceForNeed } from "./overviewActions";
import { useOverviewFormat } from "./useOverviewFormat";

const NO_TASKS: FactoryTask[] = [];

export interface UseNeedActionsOptions {
  factoryId: string;
  item: NeedItem;
  onChanged: () => void;
  /** Called after an action succeeds (e.g. close the detail modal). */
  onResolved?: () => void;
}

/**
 * Shared command runner and form state for a single Needs-you item, used both
 * inline in `NeedsYouPanel` and inside `NeedDetailModal`.
 */
export function useNeedActions({ factoryId, item, onChanged, onResolved }: UseNeedActionsOptions) {
  const { t } = useOverviewFormat();
  const tasks = useAppStore((s) => s.tasksByFactory[factoryId]) ?? NO_TASKS;
  const snapshot = useAppStore((s) => s.statusByFactory[factoryId]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [mode, setMode] = useState<"changes" | "note" | null>(null);
  const [text, setText] = useState("");
  // Set synchronously, so a double click sends one command before the buttons render disabled.
  const inFlight = useRef(false);

  const run = async (work: () => Promise<unknown>): Promise<boolean> => {
    if (inFlight.current) return false;
    inFlight.current = true;
    setBusy(true);
    setError(null);
    try {
      await work();
      await useAppStore.getState().handleFactoryUpdated({ factory_id: factoryId });
      onChanged();
      onResolved?.();
      return true;
    } catch (err) {
      setError(factoryErrorMessage(err));
      return false;
    } finally {
      inFlight.current = false;
      setBusy(false);
    }
  };

  const complete = (note: string | null) => {
    if (item.event_id !== null) return run(() => completeFactoryOwnerAction(factoryId, item.event_id as number, note));
    return Promise.resolve(false);
  };

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const note = text.trim();
    if (!note || busy) return;
    const ok =
      mode === "changes" && item.task_id
        ? await run(() => requestFactoryTaskChanges(factoryId, item.task_id as string, note))
        : await complete(note);
    if (ok) {
      setMode(null);
      setText("");
    }
  };

  const openQuestion = () => {
    const ok = openSession(workspaceForNeed(item, snapshot, tasks), item.chat_session_id);
    if (!ok) {
      setError(t("needs.no_session"));
      return;
    }
    onResolved?.();
  };

  return {
    tasks,
    busy,
    error,
    mode,
    setMode,
    text,
    setText,
    complete,
    submit,
    openQuestion,
  };
}
