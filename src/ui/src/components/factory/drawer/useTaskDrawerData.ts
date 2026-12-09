import { useCallback, useEffect, useState } from "react";
import { getFactoryTaskReviewRounds, getFactoryTaskStory } from "../../../services/tauri";
import { factoryErrorMessage } from "../../../utils/factoryError";
import type { ReviewRoundDetail, TaskStory } from "../../../types/factory";

export interface TaskDrawerData {
  /** `null` until the first read lands, or when it failed (see `storyError`). */
  story: TaskStory | null;
  storyError: string | null;
  /** Empty until read, and for a task with no round records. */
  rounds: ReviewRoundDetail[];
  roundsError: string | null;
  /** Read both again now (after an answer, a stop, a loop change). */
  refresh: () => void;
}

/**
 * The drawer's story and review rounds, read when it opens and again each time
 * `cue` changes (the factory's status snapshot, which a `factory-updated`
 * event replaces). What is on screen stays while a read is under way or when
 * one fails. A read that fails shows its message; the sections that need it
 * fall back to what the drawer knew before the story existed.
 */
export function useTaskDrawerData(factoryId: string, taskId: string, cue: unknown): TaskDrawerData {
  const [story, setStory] = useState<TaskStory | null>(null);
  const [storyError, setStoryError] = useState<string | null>(null);
  const [rounds, setRounds] = useState<ReviewRoundDetail[]>([]);
  const [roundsError, setRoundsError] = useState<string | null>(null);
  const [nonce, setNonce] = useState(0);
  const refresh = useCallback(() => setNonce((n) => n + 1), []);

  useEffect(() => {
    let cancelled = false;
    // `Promise.resolve().then` also catches a wrapper that throws before it returns a promise.
    Promise.resolve()
      .then(() => getFactoryTaskStory(taskId))
      .then((s) => {
        if (cancelled) return;
        setStory(s);
        setStoryError(null);
      })
      .catch((err) => {
        if (!cancelled) setStoryError(factoryErrorMessage(err));
      });
    Promise.resolve()
      .then(() => getFactoryTaskReviewRounds(factoryId, taskId))
      .then((r) => {
        if (cancelled) return;
        setRounds(Array.isArray(r) ? r : []);
        setRoundsError(null);
      })
      .catch((err) => {
        if (!cancelled) setRoundsError(factoryErrorMessage(err));
      });
    return () => {
      cancelled = true;
    };
  }, [factoryId, taskId, cue, nonce]);

  return { story, storyError, rounds, roundsError, refresh };
}
