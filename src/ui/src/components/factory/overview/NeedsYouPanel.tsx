import { useRef, useState, type FormEvent } from "react";
import { AgentStatus, Button } from "../../ui";
import { completeFactoryOwnerAction, openUrl, requestFactoryTaskChanges } from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import { factoryErrorMessage } from "../../../utils/factoryError";
import type { DeliveryMode, FactoryOverview, FactoryTask, NeedItem } from "../../../types/factory";
import { BudgetHeldNote } from "../BudgetHeldNote";
import { CHANGE_NOTE_MAX_CHARS } from "../ApprovalControls";
import { Panel } from "../shared/Panel";
import { NeedItemExtra } from "./NeedItemExtra";
import { openSession, workspaceForNeed } from "./overviewActions";
import { approveKey, blockedOutside, needTitle, needView, tick, waitingItems } from "./overviewModel";
import { useOverviewFormat } from "./useOverviewFormat";
import { TaskTitleLink } from "./TaskTitleLink";
import styles from "./FactoryOverview.module.css";

const NO_TASKS: FactoryTask[] = [];

interface NeedsYouPanelProps {
  factoryId: string;
  overview: FactoryOverview;
  fetchedAt: number;
  now: number;
  onChanged: () => void;
  onOpenTask: (taskId: string | null) => void;
}

/**
 * Everything waiting on the owner in one list, in the order the backend
 * gives (most unblocked first, then oldest), each with its action inline.
 */
export function NeedsYouPanel({ factoryId, overview, fetchedAt, now, onChanged, onOpenTask }: NeedsYouPanelProps) {
  const { t, dur } = useOverviewFormat();
  const snapshot = useAppStore((s) => s.statusByFactory[factoryId]);
  const items = overview.needs_you;
  const count = waitingItems(items).length;
  const outside = blockedOutside(overview.up_next);
  let firstApproval = true;
  return (
    <Panel
      title={t("needs.title")}
      titleId="overview-needs-title"
      glyph={<AgentStatus state="needs-you" decorative />}
      count={count}
      note={t("needs.note")}
    >
      <BudgetHeldNote snapshot={snapshot} where="owner" />
      {items.length === 0 ? (
        <p className={styles.empty}>{t("needs.empty")}</p>
      ) : (
        <ul className={styles.list}>
          {items.map((item, index) => {
            const primary = needView(item) === "approval" && firstApproval;
            if (needView(item) === "approval") firstApproval = false;
            return (
              <NeedRow
                key={item.event_id ?? `${item.run_id ?? item.task_id ?? "need"}-${index}`}
                factoryId={factoryId}
                deliveryMode={overview.delivery_mode ?? "per_task_pr"}
                item={item}
                primary={primary}
                waited={dur(tick(item.waiting_seconds, fetchedAt, now))}
                onChanged={onChanged}
                onOpenTask={onOpenTask}
              />
            );
          })}
        </ul>
      )}
      {outside && (
        <p className={styles.outside} data-testid="outside-factory">
          {t("needs.outside", { count: outside.count, reason: outside.reason })}
        </p>
      )}
    </Panel>
  );
}

interface NeedRowProps {
  factoryId: string;
  deliveryMode: DeliveryMode;
  item: NeedItem;
  primary: boolean;
  waited: string;
  onChanged: () => void;
  onOpenTask: (taskId: string | null) => void;
}

function NeedRow({ factoryId, deliveryMode, item, primary, waited, onChanged, onOpenTask }: NeedRowProps) {
  const { t, td } = useOverviewFormat();
  const tasks = useAppStore((s) => s.tasksByFactory[factoryId]) ?? NO_TASKS;
  const snapshot = useAppStore((s) => s.statusByFactory[factoryId]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [mode, setMode] = useState<"changes" | "note" | null>(null);
  // The need is the review loop's ask: its card answers it, so no generic Done or note.
  const [loopAsk, setLoopAsk] = useState(false);
  // Set synchronously, so a double click sends one command before the buttons render disabled.
  const inFlight = useRef(false);
  const [text, setText] = useState("");
  const view = needView(item);
  const title = needTitle(item, tasks);

  const run = async (work: () => Promise<unknown>): Promise<boolean> => {
    if (inFlight.current) return false;
    inFlight.current = true;
    setBusy(true);
    setError(null);
    try {
      await work();
      await useAppStore.getState().handleFactoryUpdated({ factory_id: factoryId });
      onChanged();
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
    if (!ok) setError(t("needs.no_session"));
  };

  let heading: string;
  let detail: string | null = null;
  if (view === "approval") {
    heading = t("needs.approve_title", { title: title ?? t("needs.untitled") });
    if (item.review && item.review.reviewers > 0) {
      const blocking = item.review.open_blocking ?? item.review.blocking;
      detail = t(blocking > 0 ? "needs.review_blocking" : "needs.review_clean", {
        count: item.review.reviewers,
        blocking,
      });
    }
    if (item.merge_after_approval && deliveryMode !== "integration_branch") {
      detail = detail ? `${detail} ${t("needs.merge_note")}` : t("needs.merge_note");
    }
  } else if (view === "question") {
    heading = t("needs.question_title", { title: title ?? t("needs.untitled") });
    detail = item.summary || null;
  } else {
    heading = item.summary;
    if (view === "action" && title) detail = t("needs.action_task", { title });
  }

  return (
    <li className={styles.need} data-need-kind={view} data-task-id={item.task_id ?? undefined}>
      <div className={styles.needBody}>
        <div className={styles.needTitle}>
          <TaskTitleLink factoryId={factoryId} taskId={item.task_id}>
            {heading}
          </TaskTitleLink>
        </div>
        {detail && <div className={styles.needDetail}>{detail}</div>}
        {view === "other" && item.summary && heading !== item.summary && (
          <div className={styles.needDetail}>{item.summary}</div>
        )}
        <NeedItemExtra factoryId={factoryId} item={item} onAsk={setLoopAsk} />
        {mode === null && (
          <div className={styles.needActions}>
            {view === "approval" && (
              <>
                {item.event_id !== null && (
                  <Button
                    size="sm"
                    variant={primary ? "primary" : "secondary"}
                    disabled={busy}
                    onClick={() => void complete(null)}
                    aria-label={td(`${approveKey(item, deliveryMode)}_aria`, { title: title ?? "" })}
                  >
                    {td(approveKey(item, deliveryMode))}
                  </Button>
                )}
                {item.task_id && (
                  <Button size="sm" disabled={busy} onClick={() => setMode("changes")}>
                    {t("needs.request_changes")}
                  </Button>
                )}
                {item.pr_url && (
                  <Button size="sm" onClick={() => void openUrl(item.pr_url as string).catch(() => {})}>
                    {t("needs.open_pr")}
                  </Button>
                )}
              </>
            )}
            {view === "question" && (
              <Button size="sm" onClick={openQuestion}>
                {t("needs.open_session")}
              </Button>
            )}
            {view === "action" && item.event_id !== null && !loopAsk && (
              <>
                <Button size="sm" disabled={busy} onClick={() => void complete(null)}>
                  {t("needs.mark_done")}
                </Button>
                <Button size="sm" variant="ghost" disabled={busy} onClick={() => setMode("note")}>
                  {t("needs.add_note")}
                </Button>
              </>
            )}
            {view === "other" && (
              <Button size="sm" onClick={() => onOpenTask(item.task_id)}>
                {t("needs.open_task")}
              </Button>
            )}
          </div>
        )}
        {mode !== null && (
          <form className={styles.needForm} onSubmit={(e) => void submit(e)}>
            <textarea
              className={styles.textarea}
              rows={2}
              value={text}
              maxLength={CHANGE_NOTE_MAX_CHARS}
              onChange={(e) => setText(e.target.value)}
              placeholder={t(mode === "changes" ? "needs.changes_placeholder" : "needs.note_placeholder")}
              aria-label={t(mode === "changes" ? "needs.changes_aria" : "needs.note_aria", { title: title ?? heading })}
              autoFocus
            />
            <div className={styles.needActions}>
              <Button size="sm" variant="ghost" disabled={busy} onClick={() => setMode(null)}>
                {t("common.cancel")}
              </Button>
              <Button size="sm" type="submit" disabled={busy || !text.trim()}>
                {t(mode === "changes" ? "needs.send_changes" : "needs.send_note")}
              </Button>
            </div>
          </form>
        )}
        {error && (
          <p className={styles.errorText} role="alert">
            {error}
          </p>
        )}
      </div>
      <div className={styles.needMeta}>
        <span className={styles.mono}>{waited}</span>
        {item.unblocks > 0 && <span className={styles.dim}>{t("needs.unblocks", { count: item.unblocks })}</span>}
      </div>
    </li>
  );
}
