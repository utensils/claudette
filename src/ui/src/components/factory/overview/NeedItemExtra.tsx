import { useEffect, useState } from "react";
import { getFactoryTaskReviewRounds } from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import type { FactoryTask, NeedItem, ReviewRoundDetail } from "../../../types/factory";
import { ReviewLoopAsk } from "../drawer/ReviewLoopAsk";
import { waitingRound } from "../drawer/roundsModel";
import { needTitle } from "./overviewModel";

export interface NeedItemExtraProps {
  factoryId: string;
  item: NeedItem;
  /** Told whether this need is the review loop's ask, so the panel can drop its generic buttons. */
  onAsk?: (isAsk: boolean) => void;
}

const NO_TASKS: FactoryTask[] = [];

/**
 * Slot under a need's summary for kind-specific detail. A need that is the
 * review loop's ask (an owner action on a task whose newest round waits on
 * you, with that action as its ask) shows the same card as the task drawer, so
 * the answer can be given here. Any other need draws nothing.
 */
export function NeedItemExtra({ factoryId, item, onAsk }: NeedItemExtraProps) {
  const tasks = useAppStore((s) => s.tasksByFactory[factoryId]) ?? NO_TASKS;
  const [rounds, setRounds] = useState<ReviewRoundDetail[]>([]);
  const [nonce, setNonce] = useState(0);
  const taskId = item.task_id;
  const eventId = item.event_id;

  useEffect(() => {
    if (!taskId || eventId === null) return;
    let cancelled = false;
    Promise.resolve()
      .then(() => getFactoryTaskReviewRounds(factoryId, taskId))
      .then((r) => {
        if (!cancelled) setRounds(Array.isArray(r) ? r : []);
      })
      // Not the ask, or the rounds could not be read: the need keeps its own buttons.
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [factoryId, taskId, eventId, nonce]);

  const waiting = waitingRound(rounds);
  const isAsk = !!taskId && !!waiting && waiting.ask_action_id === eventId;
  useEffect(() => {
    onAsk?.(isAsk);
  }, [isAsk, onAsk]);
  if (!taskId || !waiting || !isAsk) return null;
  return (
    <ReviewLoopAsk
      key={waiting.round}
      factoryId={factoryId}
      taskId={taskId}
      taskTitle={needTitle(item, tasks) ?? ""}
      waiting={waiting}
      rounds={rounds}
      onChanged={() => setNonce((n) => n + 1)}
    />
  );
}
