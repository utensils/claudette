import { memo, useContext, useEffect } from "react";
import { useThrottledText } from "../../hooks/useThrottledText";
import { useTypewriter } from "../../hooks/useTypewriter";
import caretStyles from "../chat/caret.module.css";
import chatStyles from "../chat/ChatPanel.module.css";
import { HighlightedMessageMarkdown } from "../chat/HighlightedMessageMarkdown";
import { ScrollContext } from "../chat/ScrollContext";
import { StreamingContext } from "../chat/StreamingContext";

const STREAMING_MARKDOWN_THROTTLE_MIN_CHARS = 2_000;
const STREAMING_MARKDOWN_INTERVAL_MS = 80;

/**
 * Streaming assistant message for Claudette Chat, mirroring workspace chat's
 * `StreamingMessage`: typewriter reveal, throttled markdown re-parsing for
 * long replies, blinking caret, and collapsible code blocks.
 */
export const AppChatStreamingMessage = memo(function AppChatStreamingMessage({
  content,
  isStreaming,
}: {
  content: string;
  isStreaming: boolean;
}) {
  const { handleContentChanged } = useContext(ScrollContext);
  const { displayed, showCaret } = useTypewriter(content, isStreaming);
  const markdownSource = useThrottledText(displayed, {
    intervalMs: STREAMING_MARKDOWN_INTERVAL_MS,
    minLength: STREAMING_MARKDOWN_THROTTLE_MIN_CHARS,
    enabled: showCaret,
  });

  useEffect(() => {
    handleContentChanged();
  }, [displayed, handleContentChanged]);

  if (!displayed) return null;

  return (
    <div
      className={`${chatStyles.message} ${chatStyles.role_Assistant}`}
      aria-live="polite"
      aria-busy={isStreaming}
      data-testid="app-chat-streaming-message"
    >
      <div className={chatStyles.content}>
        <StreamingContext.Provider value={isStreaming}>
          <HighlightedMessageMarkdown
            content={markdownSource}
            query=""
            collapsibleCodeBlocks
          />
        </StreamingContext.Provider>
        {showCaret && <span className={caretStyles.caret} aria-hidden="true" />}
      </div>
    </div>
  );
});
