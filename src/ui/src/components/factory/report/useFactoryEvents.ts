import { useEffect, useRef, useState } from "react";
import { listFactoryTaskEvents } from "../../../services/tauri";
import { factoryErrorMessage } from "../../../utils/factoryError";
import type { FactoryEvent } from "../../../types/factory";

export interface FactoryEvents {
  /** `null` until the first read lands. */
  events: FactoryEvent[] | null;
  /** Why the latest read failed, if it did. What was read before stays in `events`. */
  error: string | null;
}

/**
 * The events of one task for a panel that stays open: all of them on mount,
 * then, each time `cue` changes, only the task's events since the last one
 * held (a read that is empty when nothing happened). What is on screen
 * stays there while a read is under way and when one fails.
 */
export function useFactoryEvents(factoryId: string, taskId: string, cue: unknown): FactoryEvents {
  const [events, setEvents] = useState<FactoryEvent[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const loaded = useRef<{ key: string; events: FactoryEvent[] } | null>(null);

  useEffect(() => {
    let cancelled = false;
    const key = `${factoryId}\n${taskId}`;
    const have = loaded.current?.key === key ? loaded.current.events : null;
    if (!have) setEvents(null);
    const lastId = have && have.length > 0 ? have[have.length - 1].id : 0;
    const read = listFactoryTaskEvents(factoryId, taskId, lastId).then((more) =>
      have ? (more.length > 0 ? [...have, ...more] : have) : more,
    );
    read
      .then((list) => {
        if (cancelled) return;
        loaded.current = { key, events: list };
        setEvents(list);
        setError(null);
      })
      .catch((err) => {
        if (!cancelled) setError(factoryErrorMessage(err));
      });
    return () => {
      cancelled = true;
    };
  }, [factoryId, taskId, cue]);

  return { events, error };
}
