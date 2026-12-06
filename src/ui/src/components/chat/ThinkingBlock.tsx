import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Icon } from "../ui";
import { useTypewriter } from "../../hooks/useTypewriter";
import { HighlightedPlainText } from "./HighlightedPlainText";
import styles from "./ThinkingBlock.module.css";
import caretStyles from "./caret.module.css";

interface ThinkingBlockProps {
  content: string;
  isStreaming: boolean;
  enableTypewriter?: boolean;
  inline?: boolean;
  /** Active chat-search query. When non-empty and the query matches inside
   *  this block's content, the block force-expands so matches aren't
   *  hidden behind the collapsed header. */
  searchQuery?: string;
}

export function ThinkingBlock({
  content,
  isStreaming,
  enableTypewriter,
  inline = false,
  searchQuery,
}: ThinkingBlockProps) {
  const { t } = useTranslation("chat");
  const [expanded, setExpanded] = useState(false);
  const label = isStreaming ? t("thinking_streaming") : t("thinking_chip");
  const queryMatches =
    !!searchQuery && content.toLowerCase().includes(searchQuery.toLowerCase());
  const isExpanded = inline || expanded || queryMatches;
  const { displayed, showCaret } = useTypewriter(content, isStreaming, {
    enabled: !!enableTypewriter && isExpanded,
  });

  if (!content) return null;

  const visibleContent = enableTypewriter ? displayed : content;
  const contentNode = (
    <div className={inline ? `${styles.content} ${styles.contentInline}` : styles.content}>
      {searchQuery ? (
        <HighlightedPlainText text={visibleContent} query={searchQuery} />
      ) : (
        visibleContent
      )}
      {showCaret && <span className={caretStyles.caret} aria-hidden="true" />}
    </div>
  );

  if (inline) {
    return (
      <div className={`${styles.container} ${styles.containerInline}`}>
        <div className={`${styles.header} ${styles.headerInline}`}>
          <Icon name="thinking" size={14} />
          <span className={styles.label}>{label}</span>
        </div>
        {contentNode}
      </div>
    );
  }

  return (
    <div className={styles.container}>
      <button
        className={styles.header}
        onClick={() => setExpanded(!expanded)}
        aria-expanded={isExpanded}
      >
        <span className={`${styles.chevron} ${isExpanded ? styles.chevronExpanded : ""}`}>
          ›
        </span>
        <Icon name="thinking" size={14} />
        <span className={styles.label}>{label}</span>
      </button>
      {isExpanded && contentNode}
    </div>
  );
}
