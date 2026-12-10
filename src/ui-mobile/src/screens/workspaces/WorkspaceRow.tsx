import { useRef, useState, type PointerEvent } from "react";
import { useTranslation } from "react-i18next";
import { IconButton, PillButton, StatusGlyph } from "../../design";
import { cx } from "../../design/cx";
import { shortAgo } from "../../shell/time";
import type { WorkspaceRowData } from "./model";
import styles from "./Workspaces.module.css";

export type RowAction = "stop" | "archive" | "restore";

export interface WorkspaceRowProps {
  row: WorkspaceRowData;
  now: number;
  /** The actions this phone may take on the row. */
  actions: readonly RowAction[];
  busy: boolean;
  /** The row is slid open to show its swipe actions. */
  swiped: boolean;
  onSwiped: (open: boolean) => void;
  onOpen: () => void;
  /** The non-swipe way to every action: opens the row's actions sheet. */
  onMore: () => void;
  onAction: (action: RowAction) => void;
}

const SWIPE_START = 8;
const FALLBACK_REVEAL = 160;

/** One line of state: what the agent wants or is doing, else churn, else the branch. */
export function useRowLine(row: WorkspaceRowData): string {
  const { t } = useTranslation("workspaces");
  switch (row.kind) {
    case "question":
      return t("line_question");
    case "plan":
      return t("line_plan");
    case "permission":
      return row.target ? t("line_permission_target", { target: row.target }) : t("line_permission", { tool: row.tool ?? "" });
    case "running": {
      const live = [row.tool, row.target].filter(Boolean).join(" · ");
      return live || t("line_running");
    }
    case "sleeping":
      return t("line_sleeping");
    case "archived":
      return t("line_archived", { branch: row.branch });
    case "idle":
      return row.churn ? t("line_churn", { added: row.churn.additions, removed: row.churn.deletions, branch: row.branch }) : row.branch;
  }
}

/**
 * A workspace row: the whole row opens its chat, a 44pt More button opens
 * every action in a sheet (the way VoiceOver and keyboards reach them), and
 * a swipe left slides the row over Stop, Archive or Restore as a shortcut.
 */
export function WorkspaceRow({ row, now, actions, busy, swiped, onSwiped, onOpen, onMore, onAction }: WorkspaceRowProps) {
  const { t } = useTranslation("workspaces");
  const { t: tShell } = useTranslation("shell");
  const line = useRowLine(row);
  const revealRef = useRef<HTMLDivElement>(null);
  const start = useRef<{ x: number; y: number; open: boolean } | null>(null);
  const moved = useRef(false);
  const [drag, setDrag] = useState<number | null>(null);

  const reveal = () => revealRef.current?.offsetWidth || FALLBACK_REVEAL;
  const swipeable = actions.length > 0;
  const offset = drag ?? (swiped ? -reveal() : 0);

  const down = (e: PointerEvent<HTMLDivElement>) => {
    if (!swipeable) return;
    start.current = { x: e.clientX, y: e.clientY, open: swiped };
    moved.current = false;
  };
  const move = (e: PointerEvent<HTMLDivElement>) => {
    const s = start.current;
    if (!s) return;
    const dx = e.clientX - s.x;
    if (!moved.current) {
      if (Math.abs(dx) < SWIPE_START || Math.abs(dx) < Math.abs(e.clientY - s.y)) return;
      moved.current = true;
    }
    const base = s.open ? -reveal() : 0;
    setDrag(Math.min(0, Math.max(-reveal(), base + dx)));
  };
  const up = () => {
    const s = start.current;
    start.current = null;
    if (!s || !moved.current) return;
    const pos = drag ?? 0;
    setDrag(null);
    onSwiped(pos < -reveal() / 2);
  };

  return (
    <li className={styles.item}>
      {swipeable ? (
        <div ref={revealRef} className={cx(styles.swipe, swiped && styles.swipeOpen)} aria-hidden={swiped ? undefined : true}>
          {actions.map((a) => (
            <PillButton
              key={a}
              label={t(`action_${a}`)}
              variant="default"
              disabled={busy}
              onPress={() => {
                onSwiped(false);
                onAction(a);
              }}
            />
          ))}
        </div>
      ) : null}
      <div
        className={cx(styles.front, drag !== null && styles.dragging)}
        style={{ transform: `translateX(${offset}px)` }}
        onPointerDown={down}
        onPointerMove={move}
        onPointerUp={up}
        onPointerCancel={up}
        onClickCapture={(e) => {
          if (moved.current) {
            e.stopPropagation();
            moved.current = false;
          } else if (swiped) {
            e.stopPropagation();
            onSwiped(false);
          }
        }}
      >
        <button type="button" className={styles.main} onClick={onOpen}>
          <span className={styles.glyph}>
            <StatusGlyph state={row.glyph} size="lg" label={t(`state_${row.kind}`)} decorative={line === t(`state_${row.kind}`)} />
          </span>
          <span className={styles.text}>
            <span className={styles.title}>{row.name}</span>
            <span className={styles.line}>{line}</span>
          </span>
          {row.since !== null ? <span className={styles.meta}>{shortAgo(tShell, row.since, now)}</span> : null}
        </button>
        <IconButton icon="more" variant="plain" label={t("row_actions", { name: row.name })} onPress={onMore} />
      </div>
    </li>
  );
}
