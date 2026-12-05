import { useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { ChevronDown, ChevronUp, GripVertical, MessageSquarePlus, Send, TextCursorInput } from "lucide-react";
import type { PinnedPrompt } from "../../../services/tauri";
import { Surface } from "../../ui";
import {
  behaviourOf,
  headBefore,
  type ListHead,
  type PinnedListEntry,
  type PromptBehaviour,
} from "./pinnedPromptModel";
import styles from "./PinnedPromptList.module.css";

const ICONS: Record<PromptBehaviour, typeof Send> = {
  insert: TextCursorInput,
  send: Send,
  "new-chat": MessageSquarePlus,
};

interface PinnedPromptListProps {
  entries: readonly PinnedListEntry[];
  /** Show the repository / all-repositories group heads. */
  hasRepoScope: boolean;
  repoName: string | null;
  selectedId: number | null;
  /** A not-yet-created prompt, shown selected at the end of the list. */
  draft: { selected: boolean; name: string; onSelect: () => void } | null;
  onSelect: (id: number) => void;
  /** Move a prompt one step inside its own scope. */
  onMove: (id: number, direction: -1 | 1) => void;
  /** Drop `dragId` at the position of `targetId` (same scope only). */
  onDrop: (dragId: number, targetId: number) => void;
}

/** One-line description of what clicking the prompt does. */
export function promptSummary(
  p: Pick<PinnedPrompt, "auto_send" | "new_session" | "model">,
  t: TFunction<"settings">,
): string {
  const parts = [p.auto_send ? t("pinned_prompts_summary_sends") : t("pinned_prompts_summary_inserts")];
  if (p.new_session) parts.push(t("pinned_prompts_summary_new_chat"));
  if (p.model) parts.push(p.model);
  return parts.join(" · ");
}

/** Left pane: prompts in composer order, grouped by scope and by the More cut. */
export function PinnedPromptList({
  entries,
  hasRepoScope,
  repoName,
  selectedId,
  draft,
  onSelect,
  onMove,
  onDrop,
}: PinnedPromptListProps) {
  const { t } = useTranslation("settings");
  const [dragId, setDragId] = useState<number | null>(null);
  const [overId, setOverId] = useState<number | null>(null);

  const scopeOf = (id: number) => entries.find((e) => e.prompt.id === id)?.scope ?? null;
  const siblings = (scope: "repo" | "global") => entries.filter((e) => e.scope === scope && !e.shadowed);

  const headText = (head: ListHead): string => {
    switch (head) {
      case "repo":
        return t("pinned_prompts_head_repo", { repo: repoName ?? "" });
      case "global":
        return t("pinned_prompts_head_global");
      case "more":
        return t("pinned_prompts_head_more");
      case "shadowed":
        return t("pinned_prompts_head_shadowed");
    }
  };

  const slotText = (e: PinnedListEntry): ReactNode => {
    if (e.slot === null) return t("pinned_prompts_overridden_badge");
    if (e.slot === 0) return t("pinned_prompts_slot_more");
    return t("pinned_prompts_slot_pill", { n: e.slot });
  };

  return (
    <Surface level={2} as="nav" aria-label={t("pinned_prompts_list_label")} className={styles.list}>
      {entries.map((e, i) => {
        const head = headBefore(entries, i, hasRepoScope);
        const Icon = ICONS[behaviourOf(e.prompt)];
        const group = siblings(e.scope);
        const pos = group.findIndex((x) => x.prompt.id === e.prompt.id);
        const selected = selectedId === e.prompt.id;
        const draggable = !e.shadowed;
        return (
          <div key={e.prompt.id}>
            {head && <div className={styles.head}>{headText(head)}</div>}
            <div
              className={styles.row}
              data-selected={selected || undefined}
              data-shadowed={e.shadowed || undefined}
              data-over={overId === e.prompt.id && dragId !== e.prompt.id ? "true" : undefined}
              draggable={draggable}
              onDragStart={(ev) => {
                setDragId(e.prompt.id);
                ev.dataTransfer.effectAllowed = "move";
              }}
              onDragOver={(ev) => {
                if (dragId === null || dragId === e.prompt.id || scopeOf(dragId) !== e.scope || e.shadowed) return;
                ev.preventDefault();
                setOverId(e.prompt.id);
              }}
              onDragLeave={() => setOverId((cur) => (cur === e.prompt.id ? null : cur))}
              onDrop={(ev) => {
                ev.preventDefault();
                if (dragId !== null && dragId !== e.prompt.id && scopeOf(dragId) === e.scope) {
                  onDrop(dragId, e.prompt.id);
                }
                setDragId(null);
                setOverId(null);
              }}
              onDragEnd={() => {
                setDragId(null);
                setOverId(null);
              }}
            >
              <GripVertical size={14} className={styles.grip} aria-hidden="true" />
              <button
                type="button"
                className={styles.main}
                onClick={() => onSelect(e.prompt.id)}
                aria-label={t("pinned_prompts_edit_action", { name: e.prompt.display_name })}
                aria-current={selected ? "true" : undefined}
              >
                <Icon size={14} className={styles.icon} aria-hidden="true" />
                <span className={styles.text}>
                  <span className={styles.name}>{e.prompt.display_name}</span>
                  <span className={styles.summary}>{promptSummary(e.prompt, t)}</span>
                </span>
                <span className={styles.slot}>{slotText(e)}</span>
              </button>
              {draggable && (
                <span className={styles.moves}>
                  <button
                    type="button"
                    className={styles.iconButton}
                    disabled={pos <= 0}
                    onClick={() => onMove(e.prompt.id, -1)}
                    aria-label={t("pinned_prompts_move_up")}
                    title={t("pinned_prompts_move_up")}
                  >
                    <ChevronUp size={14} />
                  </button>
                  <button
                    type="button"
                    className={styles.iconButton}
                    disabled={pos < 0 || pos >= group.length - 1}
                    onClick={() => onMove(e.prompt.id, 1)}
                    aria-label={t("pinned_prompts_move_down")}
                    title={t("pinned_prompts_move_down")}
                  >
                    <ChevronDown size={14} />
                  </button>
                </span>
              )}
            </div>
          </div>
        );
      })}
      {draft && (
        <div className={styles.row} data-selected={draft.selected || undefined}>
          <button type="button" className={styles.main} onClick={draft.onSelect} aria-current={draft.selected ? "true" : undefined}>
            <TextCursorInput size={14} className={styles.icon} aria-hidden="true" />
            <span className={styles.text}>
              <span className={styles.name}>{draft.name.trim() || t("pinned_prompts_draft_row")}</span>
              <span className={styles.summary}>{t("pinned_prompts_draft_row")}</span>
            </span>
          </button>
        </div>
      )}
    </Surface>
  );
}
