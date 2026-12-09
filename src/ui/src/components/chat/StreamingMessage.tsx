import { memo, useCallback, useContext, useEffect } from "react";
import { useAppStore } from "../../stores/useAppStore";
import { useTypewriter } from "../../hooks/useTypewriter";
import { useThrottledText } from "../../hooks/useThrottledText";
import { HighlightedMessageMarkdown } from "./HighlightedMessageMarkdown";
import { StreamingContext } from "./StreamingContext";
import { ScrollContext } from "./ScrollContext";
import { monacoFileLinkTarget } from "./chatFileLinks";
import { tryOpenAgentFileTab } from "../../utils/agentFiles";
import { useWorkspaceFileIndex } from "./useWorkspaceFileIndex";
import styles from "./ChatPanel.module.css";
import caretStyles from "./caret.module.css";

/** Below this length a full markdown re-parse per typewriter tick is cheap
 *  enough to keep; above it, parse cost grows with every token. */
const STREAMING_MARKDOWN_THROTTLE_MIN_CHARS = 2_000;
const STREAMING_MARKDOWN_INTERVAL_MS = 80;

/**
 * Isolated streaming message component — runs the typewriter reveal at a steady
 * rate while the agent streams, and keeps draining the latched text after
 * streamingContent clears so the transition to the completed message is smooth
 * (the just-added chat message is hidden behind pendingTypewriter until drain
 * completes).
 */
export const StreamingMessage = memo(function StreamingMessage({
  sessionId,
  workspaceId,
  isStreaming,
  searchQuery,
}: {
  sessionId: string;
  workspaceId: string;
  isStreaming: boolean;
  searchQuery: string;
}) {
  const streaming = useAppStore((s) => s.streamingContent[sessionId] || "");
  const pendingText = useAppStore(
    (s) => s.pendingTypewriter[sessionId]?.text ?? "",
  );
  const finishTypewriterDrain = useAppStore((s) => s.finishTypewriterDrain);
  const openFileTab = useAppStore((s) => s.openFileTab);
  const worktreePath = useAppStore(
    (s) => s.workspaces.find((w) => w.id === workspaceId)?.worktree_path,
  );
  const fileIndex = useWorkspaceFileIndex(workspaceId);
  const { handleContentChanged } = useContext(ScrollContext);

  const fullText = streaming || pendingText;
  const { displayed, showCaret } = useTypewriter(fullText, isStreaming);
  // Long replies re-parse markdown at ~12 Hz instead of per typewriter tick;
  // the final drained text always lands (throttle is off once the caret
  // goes away, so the hand-off to the completed message is exact).
  const markdownSource = useThrottledText(displayed, {
    intervalMs: STREAMING_MARKDOWN_INTERVAL_MS,
    minLength: STREAMING_MARKDOWN_THROTTLE_MIN_CHARS,
    enabled: showCaret,
  });

  useEffect(() => {
    handleContentChanged();
  }, [displayed, handleContentChanged]);

  // Drain complete + we're in pending-typewriter phase → release the hidden
  // completed message so it takes over visually without a jump. Also clears
  // streamingThinking in the same store update so StreamingThinkingBlock
  // unmounts atomically with the completed message unhiding.
  useEffect(() => {
    if (!showCaret && !streaming && pendingText) {
      finishTypewriterDrain(sessionId);
    }
  }, [showCaret, streaming, pendingText, sessionId, finishTypewriterDrain]);

  const openFileInMonaco = useCallback(
    (filePath: string) => {
      if (tryOpenAgentFileTab(workspaceId, filePath, openFileTab)) return true;
      const target = monacoFileLinkTarget(filePath, worktreePath);
      if (!target) return false;
      openFileTab(workspaceId, target.path, target.revealTarget);
      return true;
    },
    [openFileTab, workspaceId, worktreePath],
  );

  if (!displayed) return null;

  return (
    <div
      className={`${styles.message} ${styles.role_Assistant}`}
      aria-live="polite"
      aria-busy={isStreaming}
    >
      <div className={styles.content}>
        <StreamingContext.Provider value={isStreaming || pendingText.length > 0}>
          <HighlightedMessageMarkdown
            content={markdownSource}
            query={searchQuery}
            onOpenFile={openFileInMonaco}
            resolveFilePath={fileIndex.resolve}
            collapsibleCodeBlocks
          />
        </StreamingContext.Provider>
        {showCaret && <span className={caretStyles.caret} aria-hidden="true" />}
      </div>
    </div>
  );
});
