import { useEffect, useRef, useState } from "react";
import type { KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { Icon } from "../ui";
import type { QueuedMessage } from "../../stores/useAppStore";
import {
  isQueuedEditCancelShortcut,
  isQueuedEditSaveShortcut,
  resolveQueuedMentionFiles,
} from "./queuedMessageEditing";
import { BotPillList } from "./bots/BotPill";
import { DocRefCountChip } from "./documents/DocRefPill";
import { countQueuedChoices, queuedBots, rejoinQueuedContent, splitQueuedContent } from "./documents/queuedDocRefs";
import styles from "./ChatPanel.module.css";

interface QueuedMessageUpdates {
  content: string;
  mentionedFiles?: string[] | undefined;
}

interface QueuedMessagesPopoverProps {
  queuedMessages: QueuedMessage[];
  isRemote: boolean;
  isRunning: boolean;
  supportsMidTurnSteer?: boolean;
  isSteeringQueued: boolean;
  steerQueuedTooltip: string;
  /** The bot that edits files, while messages to the chat's agent wait for it. */
  editingBot?: string | null;
  onEditingChange: (isEditing: boolean) => void;
  onClearQueue: () => void;
  onRemoveMessage: (queuedMessageId: string) => void;
  onSteerMessage: (queuedMessageId: string) => void;
  onUpdateMessage: (queuedMessageId: string, updates: QueuedMessageUpdates) => void;
}

export function QueuedMessagesPopover({
  queuedMessages,
  isRemote,
  isRunning,
  supportsMidTurnSteer = true,
  isSteeringQueued,
  steerQueuedTooltip,
  editingBot = null,
  onEditingChange,
  onClearQueue,
  onRemoveMessage,
  onSteerMessage,
  onUpdateMessage,
}: QueuedMessagesPopoverProps) {
  const { t } = useTranslation("chat");
  const [editingQueuedMessageId, setEditingQueuedMessageId] = useState<string | null>(null);
  const [queuedEditDraft, setQueuedEditDraft] = useState("");
  const queuedEditRef = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    return () => onEditingChange(false);
  }, [onEditingChange]);

  useEffect(() => {
    if (!editingQueuedMessageId) return;
    if (queuedMessages.some((message) => message.id === editingQueuedMessageId)) return;
    setEditingQueuedMessageId(null);
    setQueuedEditDraft("");
    onEditingChange(false);
  }, [editingQueuedMessageId, queuedMessages, onEditingChange]);

  useEffect(() => {
    if (!editingQueuedMessageId) return;
    const textarea = queuedEditRef.current;
    if (!textarea) return;
    textarea.focus();
    const cursor = textarea.value.length;
    textarea.setSelectionRange(cursor, cursor);
  }, [editingQueuedMessageId]);

  const cancelQueuedMessageEdit = () => {
    onEditingChange(false);
    setEditingQueuedMessageId(null);
    setQueuedEditDraft("");
  };

  const startQueuedMessageEdit = (message: QueuedMessage) => {
    onEditingChange(true);
    setEditingQueuedMessageId(message.id);
    setQueuedEditDraft(splitQueuedContent(message.content).text);
  };

  const saveQueuedMessageEdit = () => {
    if (!editingQueuedMessageId) return;
    const queuedMessage = queuedMessages.find(
      (message) => message.id === editingQueuedMessageId,
    );
    if (!queuedMessage) {
      cancelQueuedMessageEdit();
      return;
    }

    const hasAttachments = (queuedMessage.attachments?.length ?? 0) > 0;
    const hasDocRefs = splitQueuedContent(queuedMessage.content).refCount > 0;
    if (queuedEditDraft.trim().length === 0 && !hasAttachments && !hasDocRefs) return;

    onUpdateMessage(queuedMessage.id, {
      content: rejoinQueuedContent(queuedMessage.content, queuedEditDraft),
      mentionedFiles: resolveQueuedMentionFiles(
        queuedEditDraft,
        queuedMessage.mentionedFiles,
      ),
    });
    cancelQueuedMessageEdit();
  };

  const handleQueuedEditKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (isQueuedEditSaveShortcut(e)) {
      e.preventDefault();
      saveQueuedMessageEdit();
      return;
    }
    if (isQueuedEditCancelShortcut(e)) {
      e.preventDefault();
      cancelQueuedMessageEdit();
    }
  };

  const removeQueuedMessageAndCancelEdit = (queuedMessageId: string) => {
    onRemoveMessage(queuedMessageId);
    if (editingQueuedMessageId === queuedMessageId) cancelQueuedMessageEdit();
  };

  return (
    <div className={styles.queuedPopover}>
      <div className={styles.queuedPopoverHeader}>
        <span className={styles.queuedLabel}>
          {t("queued_label")} · {queuedMessages.length}
        </span>
        <button
          className={styles.queuedClearAll}
          onClick={onClearQueue}
          title={t("clear_queue")}
          aria-label={t("clear_queue")}
        >
          {t("clear_queue")}
        </button>
      </div>
      <div className={styles.queuedList}>
        {queuedMessages.map((message) => {
          const { text: typed, refCount } = splitQueuedContent(message.content);
          const bots = queuedBots(message.content);
          const content = typed.trim();
          const fallback = message.attachments?.length
            ? message.attachments.map((attachment) => attachment.filename).join(", ")
            : t("queued_attachment_fallback");
          const isEditing = editingQueuedMessageId === message.id;
          const steers = isRunning && bots.length === 0;
          // A bot that has to wait does so by itself, so its message may go.
          const waits = editingBot !== null && bots.length === 0;
          let sendTooltip = steers ? steerQueuedTooltip : t("send_message");
          if (waits) sendTooltip = t("bot_editing_notice", { name: editingBot });
          const canSaveEdit =
            queuedEditDraft.trim().length > 0 ||
            (message.attachments?.length ?? 0) > 0 ||
            refCount > 0;
          return (
            <div
              className={`${styles.queuedMessage}${isEditing ? ` ${styles.queuedMessageEditing}` : ""}`}
              key={message.id}
            >
              <span className={styles.queuedIcon} aria-hidden="true">
                <Icon name="reply-into" size={14} />
              </span>
              {isEditing ? (
                <div className={styles.queuedEditForm}>
                  <textarea
                    ref={queuedEditRef}
                    className={styles.queuedEditTextarea}
                    value={queuedEditDraft}
                    rows={2}
                    onChange={(e) => setQueuedEditDraft(e.target.value)}
                    onKeyDown={handleQueuedEditKeyDown}
                    placeholder={fallback}
                    aria-label={t("edit_queued")}
                    spellCheck={false}
                  />
                  <DocRefCountChip count={refCount} choices={countQueuedChoices(message.content)} />
                  <BotPillList bots={bots} />
                  <div className={styles.queuedEditActions}>
                    <button
                      className={styles.queuedEditSave}
                      onClick={saveQueuedMessageEdit}
                      disabled={!canSaveEdit}
                      title={t("save_queued_edit")}
                      aria-label={t("save_queued_edit")}
                    >
                      <Icon name="check" size={14} />
                    </button>
                    <button
                      className={styles.queuedEditCancel}
                      onClick={cancelQueuedMessageEdit}
                      title={t("cancel_queued_edit")}
                      aria-label={t("cancel_queued_edit")}
                    >
                      <Icon name="close" size={14} />
                    </button>
                  </div>
                </div>
              ) : (
                <>
                  <span className={styles.queuedContent}>
                    <BotPillList bots={bots} />
                    {content || (refCount > 0 ? null : fallback)}
                    <DocRefCountChip count={refCount} choices={countQueuedChoices(message.content)} />
                  </span>
                  <button
                    className={styles.queuedEdit}
                    onClick={() => startQueuedMessageEdit(message)}
                    title={t("edit_queued")}
                    aria-label={t("edit_queued")}
                  >
                    <Icon name="edit" size={14} />
                  </button>
                  {!isRemote && (!isRunning || supportsMidTurnSteer || bots.length > 0) && (
                    <button
                      className={styles.queuedSteer}
                      onClick={() => {
                        if (!waits) onSteerMessage(message.id);
                      }}
                      disabled={isSteeringQueued}
                      // Not `disabled`: the reason has to be reachable by keyboard.
                      aria-disabled={waits || undefined}
                      aria-description={waits ? sendTooltip : undefined}
                      aria-busy={isSteeringQueued}
                      data-tooltip={sendTooltip}
                      aria-label={steers ? t("steer_queued") : t("send_message")}
                    >
                      {/* No spinner while steering: the button disables and the
                          pending-steer row under the composer shows it. */}
                      <Icon name="send" size={14} />
                      <span>{steers ? t("steer_queued_short") : t("agent_question_send")}</span>
                    </button>
                  )}
                </>
              )}
              <button
                className={styles.queuedCancel}
                onClick={() => removeQueuedMessageAndCancelEdit(message.id)}
                title={t("cancel_queued")}
                aria-label={t("cancel_queued")}
              >
                <Icon name="delete" size={14} />
              </button>
            </div>
          );
        })}
      </div>
    </div>
  );
}
