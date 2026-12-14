/**
 * Pure helpers for collapsing large plain-text pastes into compact inline
 * placeholder tokens inside the chat composer (e.g. `[Pasted text #1 +101 lines]`)
 * and expanding them back in-place when the message is sent.
 */

/** Minimum number of newlines (i.e. 9+ total lines) that triggers collapsing. */
export const PASTE_COLLAPSE_LINE_THRESHOLD = 8;

/** Minimum character count that triggers collapsing even for single/few-line pastes. */
export const PASTE_COLLAPSE_CHAR_THRESHOLD = 1000;

export interface PastedTextBlock {
  /** Monotonic 1-based paste number within the current composer draft. */
  id: number;
  /** Exact placeholder token inserted into the textarea. */
  token: string;
  /** Full normalized text (`\n` line endings) substituted on send. */
  text: string;
  /** Total number of lines (`newlines + 1`). */
  lineCount: number;
  /** Character length of `text`. */
  charCount: number;
}

export interface PastedTextTokenRange {
  start: number;
  end: number;
  block: PastedTextBlock;
}

export interface PastedTextTokenFormatters {
  lines: (index: number, extraLines: number) => string;
  chars: (index: number, charCount: number) => string;
}

export type ComposerTextSegment =
  | { kind: "text"; text: string }
  | { kind: "pastedToken"; text: string; block: PastedTextBlock };

/** Normalize clipboard line endings to `\n`, matching HTML `<textarea>` semantics. */
export function normalizePastedText(raw: string): string {
  return raw.replace(/\r\n?/g, "\n");
}

/** Count lines in already-normalized text. */
export function countPastedLines(normalized: string): number {
  if (normalized.length === 0) return 0;
  let lines = 1;
  for (let i = 0; i < normalized.length; i += 1) {
    if (normalized.charCodeAt(i) === 10) lines += 1;
  }
  return lines;
}

/** Whether a plain-text paste is large enough to collapse into a token. */
export function shouldCollapsePastedText(raw: string): boolean {
  const normalized = normalizePastedText(raw);
  if (normalized.length >= PASTE_COLLAPSE_CHAR_THRESHOLD) return true;
  const extraLines = countPastedLines(normalized) - 1;
  return extraLines >= PASTE_COLLAPSE_LINE_THRESHOLD;
}

/** Build the compact inline token string for a collapsed paste. */
export function formatPastedTextToken(
  index: number,
  lineCount: number,
  charCount: number,
  formatters?: PastedTextTokenFormatters,
): string {
  const extraLines = Math.max(0, lineCount - 1);
  if (extraLines >= PASTE_COLLAPSE_LINE_THRESHOLD) {
    const formatted = formatters?.lines(index, extraLines);
    return formatted || `[Pasted text #${index} +${extraLines} lines]`;
  }
  const formatted = formatters?.chars(index, charCount);
  return formatted || `[Pasted text #${index} · ${charCount} chars]`;
}

/**
 * Single-pass left-to-right scan for all active pasted-text tokens in `text`.
 * Matching is non-overlapping; ties at the same start offset prefer the longer
 * token. Because matching operates strictly on the original `text`, a token
 * string appearing inside another block's expanded body is never re-matched.
 */
export function findActivePastedTokenRanges(
  text: string,
  blocks: readonly PastedTextBlock[],
): PastedTextTokenRange[] {
  if (!text || blocks.length === 0) return [];
  const candidates = blocks.filter((b) => b.token.length > 0);
  if (candidates.length === 0) return [];

  const ranges: PastedTextTokenRange[] = [];
  let cursor = 0;

  while (cursor < text.length) {
    let bestStart = -1;
    let bestBlock: PastedTextBlock | null = null;

    for (const block of candidates) {
      const idx = text.indexOf(block.token, cursor);
      if (idx === -1) continue;
      if (
        bestStart === -1 ||
        idx < bestStart ||
        (idx === bestStart &&
          bestBlock !== null &&
          block.token.length > bestBlock.token.length)
      ) {
        bestStart = idx;
        bestBlock = block;
      }
    }

    if (bestStart === -1 || !bestBlock) break;
    const end = bestStart + bestBlock.token.length;
    ranges.push({ start: bestStart, end, block: bestBlock });
    cursor = end;
  }

  return ranges;
}

/**
 * Expand every active pasted-text token in `text` back to its full content in
 * a single pass. Tokens that were edited or deleted from `text` are ignored;
 * literal text inside an expanded block is never re-scanned for other tokens.
 */
export function expandPastedTextTokens(
  text: string,
  blocks: readonly PastedTextBlock[],
): string {
  const ranges = findActivePastedTokenRanges(text, blocks);
  if (ranges.length === 0) return text;

  let out = "";
  let cursor = 0;
  for (const range of ranges) {
    if (range.start > cursor) {
      out += text.slice(cursor, range.start);
    }
    out += range.block.text;
    cursor = range.end;
  }
  if (cursor < text.length) {
    out += text.slice(cursor);
  }
  return out;
}

/**
 * If a collapsed caret sits at the boundary of (or inside) an active token
 * when pressing Backspace or Delete, return the token range so the whole token
 * can be deleted atomically in one keystroke.
 */
export function findAtomicDeleteTokenRange(
  text: string,
  cursorPos: number,
  key: "Backspace" | "Delete",
  blocks: readonly PastedTextBlock[],
): PastedTextTokenRange | null {
  const ranges = findActivePastedTokenRanges(text, blocks);
  for (const range of ranges) {
    if (key === "Backspace" && cursorPos > range.start && cursorPos <= range.end) {
      return range;
    }
    if (key === "Delete" && cursorPos >= range.start && cursorPos < range.end) {
      return range;
    }
  }
  return null;
}

/** Split `text` into plain-text and active pasted-token segments for highlighting. */
export function splitTextWithPastedTokens(
  text: string,
  blocks: readonly PastedTextBlock[],
): ComposerTextSegment[] {
  const ranges = findActivePastedTokenRanges(text, blocks);
  if (ranges.length === 0) return [{ kind: "text", text }];

  const segments: ComposerTextSegment[] = [];
  let cursor = 0;
  for (const range of ranges) {
    if (range.start > cursor) {
      segments.push({ kind: "text", text: text.slice(cursor, range.start) });
    }
    segments.push({
      kind: "pastedToken",
      text: text.slice(range.start, range.end),
      block: range.block,
    });
    cursor = range.end;
  }
  if (cursor < text.length) {
    segments.push({ kind: "text", text: text.slice(cursor) });
  }
  return segments;
}
