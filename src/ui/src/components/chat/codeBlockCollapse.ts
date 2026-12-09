import { createContext, isValidElement, type ReactNode } from "react";
import { findAllRanges } from "../../utils/textSearch";

/**
 * Fenced code/text blocks in chat with more than this many lines start
 * collapsed into a compact expandable preview. Picked well above the ~8-line
 * collapsed preview so a block never collapses to hide just 2–3 lines.
 */
export const CODE_BLOCK_COLLAPSE_MIN_LINES = 15;

/**
 * Rendered height (px) above which a block collapses even when it has fewer
 * than `CODE_BLOCK_COLLAPSE_MIN_LINES` explicit newlines (for example, a few
 * long wrapped prose paragraphs inside a fenced block).
 */
export const CODE_BLOCK_COLLAPSE_MAX_HEIGHT_PX = 340;

/**
 * Enables collapsible preview behavior for large `<CodeBlock>` instances
 * rendered inside chat messages while leaving file/diff previews, plans, and
 * tool details expanded.
 */
export const CodeBlockCollapsibleContext = createContext(false);

/**
 * Carries the active chat search query directly to `<CodeBlock>` without
 * making `<MessageMarkdown>` re-parse markdown on every search keystroke.
 */
export const CodeBlockSearchContext = createContext("");

/**
 * Recursively extract plain text from React children (including wrapped
 * elements such as `<HighlightedCode>`).
 */
export function extractCodeBlockText(node: ReactNode): string {
  if (typeof node === "string") return node;
  if (typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(extractCodeBlockText).join("");
  if (isValidElement<{ children?: ReactNode }>(node)) {
    return extractCodeBlockText(node.props.children);
  }
  return "";
}

/**
 * Count logical lines in a code block, stripping the single trailing newline
 * that markdown parsers append before the closing fence.
 */
export function countCodeBlockLines(text: string): number {
  const normalized = text.replace(/\r?\n$/, "");
  if (normalized.length === 0) return 0;
  return normalized.split(/\r?\n/).length;
}

export function shouldCollapseByLineCount(lineCount: number): boolean {
  return lineCount > CODE_BLOCK_COLLAPSE_MIN_LINES;
}

/**
 * True when an active chat search query matches inside the block's text so
 * collapsed blocks auto-expand to keep matches visible and scrollable.
 */
export function matchesCodeBlockSearch(text: string, query: string): boolean {
  if (!query || !text) return false;
  return findAllRanges(text, query).length > 0;
}
