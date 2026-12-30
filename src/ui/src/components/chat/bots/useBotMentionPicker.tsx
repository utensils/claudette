import { useCallback, useEffect, useMemo, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { listBots } from "../../../services/tauri/bots";
import { useAppStore } from "../../../stores/useAppStore";
import type { Bot, BotList } from "../../../types/bots";
import { Icon } from "../../ui";
import { revealInvisible } from "../../../utils/revealInvisible";
import { removeMentionToken } from "../documents/useDocumentMentionPicker";
import pickerStyles from "../FileMentionPicker.module.css";
import { MAX_BOTS_PER_MESSAGE, sameBot, type BotRef } from "./botMessage";
import { isBotSession } from "./botRunModel";

const NONE: Bot[] = [];

/** What was last read, and the workspace it is for. */
interface Loaded {
  workspaceId: string;
  bots: Bot[];
  failed: boolean;
}

/**
 * The bots that would start if called now. Mirrors `bots::check_run`: one with
 * problems or behind another of the same handle never runs, and a repository's
 * needs the owner's approval (`access` is null without it) and a trusted
 * workspace.
 */
export function runnableBots({ bots, workspace_trust }: BotList): Bot[] {
  return bots.flatMap((entry) =>
    entry.bot !== null &&
    entry.issues.length === 0 &&
    entry.shadowed_by === null &&
    (entry.source !== "repository" || workspace_trust === "trusted") &&
    entry.access !== null
      ? [entry.bot]
      : [],
  );
}

const botName = (bot: Bot) => (bot.name.trim() === "" ? bot.handle : bot.name);

/** Bots whose handle or name contains the query, without those already added. */
export function matchBots(bots: readonly Bot[], query: string, added: readonly BotRef[]): Bot[] {
  const q = query.toLowerCase();
  return bots.filter(
    (bot) =>
      (bot.handle.toLowerCase().includes(q) || bot.name.toLowerCase().includes(q)) &&
      !added.some((b) => sameBot(b.handle, bot.handle)),
  );
}

const NO_BOTS: BotRef[] = [];

/**
 * The bots of the `@` picker. Choosing one removes the typed `@query` and adds
 * a pill, as for documents. None are offered in a remote workspace, whose
 * files are not on this machine, or in a bot's own tab.
 */
export function useBotMentionPicker({
  sessionId,
  workspaceId,
  repoId,
  mentionQuery,
  isRemote,
  chatInput,
  cursorPos,
  setChatInput,
  setCursorPos,
  textareaRef,
}: {
  sessionId: string;
  workspaceId: string;
  repoId: string | undefined;
  mentionQuery: string | null;
  isRemote: boolean;
  chatInput: string;
  cursorPos: number;
  setChatInput: (text: string) => void;
  setCursorPos: (pos: number) => void;
  textareaRef: RefObject<HTMLTextAreaElement | null>;
}) {
  const { t } = useTranslation("chat");
  const added = useAppStore((s) => s.composerBots[sessionId] ?? NO_BOTS);
  const ownTab = useAppStore((s) => isBotSession(s.workflowRuns[workspaceId], sessionId));
  const enabled = mentionQuery !== null && !isRemote && !ownTab;
  const codeTrust = useAppStore((s) => s.workspaces.find((w) => w.id === workspaceId)?.code_trust);
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  // The composer stays when another workspace is opened, so what it read for
  // the last one is not shown while the new list loads.
  const current = loaded?.workspaceId === workspaceId ? loaded : null;
  const bots = current?.bots ?? NONE;
  const failed = current?.failed ?? false;

  // Read again each time the picker opens: Settings may have changed them. Also
  // when the owner allows the workspace's code, or new code closes it again.
  useEffect(() => {
    if (!enabled) return;
    let cancelled = false;
    listBots(repoId ?? null, workspaceId)
      .then((list) => {
        if (cancelled) return;
        setLoaded({ workspaceId, bots: runnableBots(list), failed: false });
      })
      .catch((err: unknown) => {
        console.warn("Could not list bots:", err);
        if (cancelled) return;
        setLoaded({ workspaceId, bots: NONE, failed: true });
      });
    return () => {
      cancelled = true;
    };
  }, [enabled, repoId, workspaceId, codeTrust]);

  const matches = useMemo(
    () => (enabled ? matchBots(bots, mentionQuery ?? "", added) : NONE),
    [enabled, bots, mentionQuery, added],
  );

  const select = useCallback(
    (bot: Bot) => {
      const store = useAppStore.getState();
      const result = store.addComposerBot(sessionId, { handle: bot.handle, name: botName(bot) });
      if (result === "full") store.addToast(t("bot_too_many", { count: MAX_BOTS_PER_MESSAGE }));
      if (result !== "added") return;
      const next = removeMentionToken(chatInput, cursorPos);
      setChatInput(next.text);
      setCursorPos(next.cursor);
      requestAnimationFrame(() => {
        const ta = textareaRef.current;
        if (ta) {
          ta.selectionStart = ta.selectionEnd = next.cursor;
          ta.focus();
        }
      });
    },
    [sessionId, chatInput, cursorPos, setChatInput, setCursorPos, textareaRef, t],
  );

  const selectAt = (index: number): boolean => {
    const bot = matches[index];
    if (!bot) return false;
    select(bot);
    return true;
  };

  const showFailed = enabled && failed;
  const renderOptions = (firstIndex: number, selectedIndex: number, onHover: (i: number) => void) => {
    if (showFailed) {
      return (
        <div className={pickerStyles.item} role="status" data-testid="bot-mention-failed">
          <span className={pickerStyles.actionDesc}>{t("bot_mention_failed")}</span>
        </div>
      );
    }
    return matches.map((bot, i) => {
      const index = firstIndex + i;
      const selected = index === selectedIndex;
      return (
        <div
          key={`__bot__${bot.handle}`}
          role="option"
          aria-selected={selected}
          className={`${pickerStyles.item} ${selected ? pickerStyles.itemSelected : ""}`}
          onClick={() => select(bot)}
          onMouseEnter={() => onHover(index)}
          title={bot.purpose || undefined}
          data-testid="bot-mention-option"
        >
          <span className={pickerStyles.atSign} aria-hidden="true">
            <Icon name="sub-agent" size={14} />
          </span>
          <bdi className={pickerStyles.pathText}>{revealInvisible(botName(bot))}</bdi>
          <span className={pickerStyles.dirBadge}>{t("bot_mention_badge")}</span>
        </div>
      );
    });
  };

  return {
    count: matches.length,
    /** The bots could not be read, and `renderOptions` says so. */
    failed: showFailed,
    selectAt,
    renderOptions,
  };
}
