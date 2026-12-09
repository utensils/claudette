import {
  useCallback,
  useContext,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ComponentPropsWithoutRef,
  type ReactNode,
} from "react";
import { useTranslation } from "react-i18next";
import { CopyButton } from "../shared/CopyButton";
import { Icon } from "../ui";
import { ScrollContext } from "./ScrollContext";
import {
  CODE_BLOCK_COLLAPSE_MAX_HEIGHT_PX,
  CodeBlockCollapsibleContext,
  CodeBlockSearchContext,
  countCodeBlockLines,
  extractCodeBlockText,
  matchesCodeBlockSearch,
  shouldCollapseByLineCount,
} from "./codeBlockCollapse";
import styles from "./CodeBlock.module.css";

type CodeBlockProps = ComponentPropsWithoutRef<"pre"> & {
  children?: ReactNode;
  /** Override whether large blocks collapse into an expandable preview.
   *  Defaults to `CodeBlockCollapsibleContext` (true in chat messages, false
   *  in file/diff previews, plans, and tool details). */
  collapsible?: boolean;
};

export function CodeBlock({
  children,
  collapsible,
  className,
  ...props
}: CodeBlockProps) {
  const { t } = useTranslation("chat");
  const collapsibleFromContext = useContext(CodeBlockCollapsibleContext);
  const searchQuery = useContext(CodeBlockSearchContext);
  const { suppressNextAutoScrollRef } = useContext(ScrollContext);
  const isCollapsibleEnabled = collapsible ?? collapsibleFromContext;

  const preRef = useRef<HTMLPreElement>(null);
  const [expanded, setExpanded] = useState(false);
  const [overflowsHeight, setOverflowsHeight] = useState(false);

  const codeText = useMemo(
    () => (isCollapsibleEnabled ? extractCodeBlockText(children) : ""),
    [isCollapsibleEnabled, children],
  );
  const lineCount = useMemo(
    () => (isCollapsibleEnabled ? countCodeBlockLines(codeText) : 0),
    [isCollapsibleEnabled, codeText],
  );
  const collapsesByLines =
    isCollapsibleEnabled && shouldCollapseByLineCount(lineCount);

  // Catch blocks with few explicit newlines whose wrapped prose still grows
  // taller than the threshold. Skipped when line count already triggers
  // collapse (or when collapsing is disabled) so streaming large blocks don't
  // pay ResizeObserver overhead.
  useLayoutEffect(() => {
    if (!isCollapsibleEnabled || collapsesByLines) {
      setOverflowsHeight(false);
      return;
    }
    const el = preRef.current;
    if (!el) return;

    const measure = () => {
      const next = el.scrollHeight > CODE_BLOCK_COLLAPSE_MAX_HEIGHT_PX;
      setOverflowsHeight((prev) => (prev === next ? prev : next));
    };
    measure();

    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, [isCollapsibleEnabled, collapsesByLines, codeText]);

  const canCollapse = isCollapsibleEnabled && (collapsesByLines || overflowsHeight);
  const matchesSearch = useMemo(
    () => (canCollapse ? matchesCodeBlockSearch(codeText, searchQuery) : false),
    [canCollapse, codeText, searchQuery],
  );
  const isExpanded = expanded || matchesSearch;
  const isCollapsed = canCollapse && !isExpanded;

  const readCodeText = useCallback((): string | null => {
    return (
      preRef.current?.querySelector("code")?.textContent ??
      preRef.current?.textContent ??
      null
    );
  }, []);

  const handleToggle = useCallback(() => {
    if (!isExpanded) {
      // Prevent useStickyScroll from jumping to the bottom of the transcript
      // when the user expands a preview to read it in place.
      suppressNextAutoScrollRef.current = true;
    }
    setExpanded((v) => !v);
  }, [isExpanded, suppressNextAutoScrollRef]);

  if (!isCollapsibleEnabled) {
    return (
      <pre ref={preRef} className={className} {...props}>
        {children}
        <CopyButton
          variant="bare"
          className={styles.copyButton}
          source={readCodeText}
          tooltip={{ copy: t("code_block_copy"), copied: t("code_block_copied") }}
          ariaLabel={t("code_block_copy")}
          stopPropagation
        />
      </pre>
    );
  }

  const wrapperClass = [
    styles.wrapper,
    canCollapse ? styles.wrapperCollapsible : "",
    isCollapsed ? styles.wrapperCollapsed : "",
  ]
    .filter(Boolean)
    .join(" ");

  const preClass = [styles.pre, className].filter(Boolean).join(" ");

  return (
    <div
      className={wrapperClass}
      data-code-block-collapsible={canCollapse ? "true" : "false"}
      data-code-block-collapsed={isCollapsed ? "true" : "false"}
    >
      <div className={styles.preContainer}>
        <pre ref={preRef} className={preClass} {...props}>
          {children}
        </pre>
        {isCollapsed && <div className={styles.fade} aria-hidden="true" />}
        <CopyButton
          variant="bare"
          className={
            isCollapsed
              ? `${styles.copyButton} ${styles.copyButtonVisible}`
              : styles.copyButton
          }
          source={readCodeText}
          tooltip={{ copy: t("code_block_copy"), copied: t("code_block_copied") }}
          ariaLabel={t("code_block_copy")}
          stopPropagation
        />
      </div>
      {canCollapse && (
        <button
          type="button"
          className={styles.toggleBar}
          aria-expanded={isExpanded}
          data-search-ignore="true"
          onClick={handleToggle}
        >
          <Icon
            name={isExpanded ? "chevron-up" : "chevron-down"}
            size={14}
            className={styles.toggleIcon}
          />
          <span>
            {isExpanded ? t("code_block_collapse") : t("code_block_expand")}
          </span>
          {collapsesByLines && (
            <span className={styles.lineCount}>
              {t("code_block_lines", { count: lineCount })}
            </span>
          )}
        </button>
      )}
    </div>
  );
}
