import { describe, expect, it } from "vitest";
import {
  PASTE_COLLAPSE_CHAR_THRESHOLD,
  PASTE_COLLAPSE_LINE_THRESHOLD,
  countPastedLines,
  expandPastedTextTokens,
  findActivePastedTokenRanges,
  findAtomicDeleteTokenRange,
  formatPastedTextToken,
  normalizePastedText,
  shouldCollapsePastedText,
  splitTextWithPastedTokens,
  type PastedTextBlock,
} from "./pastedText";

function makeBlock(id: number, text: string): PastedTextBlock {
  const normalized = normalizePastedText(text);
  const lineCount = countPastedLines(normalized);
  const charCount = normalized.length;
  return {
    id,
    token: formatPastedTextToken(id, lineCount, charCount),
    text: normalized,
    lineCount,
    charCount,
  };
}

describe("pastedText helpers", () => {
  it("normalizes CRLF and CR line endings to LF", () => {
    expect(normalizePastedText("a\r\nb\rc\nd")).toBe("a\nb\nc\nd");
    expect(countPastedLines(normalizePastedText("a\r\nb\r\nc"))).toBe(3);
    expect(countPastedLines("")).toBe(0);
  });

  it("collapses pastes that meet the line or character thresholds", () => {
    const belowLines = Array.from({ length: PASTE_COLLAPSE_LINE_THRESHOLD }, (_, i) => `line ${i}`).join("\n");
    const atLines = Array.from({ length: PASTE_COLLAPSE_LINE_THRESHOLD + 1 }, (_, i) => `line ${i}`).join("\n");

    expect(shouldCollapsePastedText("hello world")).toBe(false);
    expect(shouldCollapsePastedText(belowLines)).toBe(false);
    expect(shouldCollapsePastedText(atLines)).toBe(true);
    expect(shouldCollapsePastedText("x".repeat(PASTE_COLLAPSE_CHAR_THRESHOLD - 1))).toBe(false);
    expect(shouldCollapsePastedText("x".repeat(PASTE_COLLAPSE_CHAR_THRESHOLD))).toBe(true);
  });

  it("formats line-based and char-based tokens", () => {
    expect(formatPastedTextToken(1, 102, 2400)).toBe("[Pasted text #1 +101 lines]");
    expect(formatPastedTextToken(2, 1, 1500)).toBe("[Pasted text #2 · 1500 chars]");
    expect(
      formatPastedTextToken(3, 20, 500, {
        lines: (index, extra) => `[Custom #${index} +${extra}L]`,
        chars: (index, chars) => `[Custom #${index} ${chars}c]`,
      }),
    ).toBe("[Custom #3 +19L]");
  });

  it("expands multiple tokens in-place in a single pass", () => {
    const b1 = makeBlock(1, Array.from({ length: 12 }, (_, i) => `A${i}`).join("\n"));
    const b2 = makeBlock(2, "z".repeat(1000));
    const draft = `Explain:\n${b1.token}\nCompare with:\n${b2.token}\nThanks!`;

    expect(expandPastedTextTokens(draft, [b1, b2])).toBe(
      `Explain:\n${b1.text}\nCompare with:\n${b2.text}\nThanks!`,
    );
  });

  it("never re-expands a token string appearing inside another block's expanded body", () => {
    const b2 = makeBlock(2, Array.from({ length: 10 }, (_, i) => `SECRET_${i}`).join("\n"));
    const b1 = makeBlock(
      1,
      [`Header with literal ${b2.token}`, ...Array.from({ length: 10 }, (_, i) => `row ${i}`)].join("\n"),
    );

    const expanded = expandPastedTextTokens(`Before ${b1.token} After`, [b1, b2]);
    expect(expanded).toBe(`Before ${b1.text} After`);
    expect(expanded).toContain(b2.token);
    expect(expanded).not.toContain("SECRET_0");
  });

  it("expands duplicated tokens and leaves edited/removed tokens untouched", () => {
    const b1 = makeBlock(1, "q".repeat(1000));
    expect(expandPastedTextTokens(`${b1.token} / ${b1.token}`, [b1])).toBe(
      `${b1.text} / ${b1.text}`,
    );
    const broken = b1.token.slice(0, -1);
    expect(expandPastedTextTokens(broken, [b1])).toBe(broken);
    expect(findActivePastedTokenRanges(broken, [b1])).toEqual([]);
  });

  it("finds atomic Backspace and Delete ranges at token boundaries and interior", () => {
    const b1 = makeBlock(1, Array.from({ length: 12 }, (_, i) => `L${i}`).join("\n"));
    const text = `hi ${b1.token} bye`;
    const start = 3;
    const end = 3 + b1.token.length;

    // Backspace: right after token or inside deletes atomically; right before does not
    expect(findAtomicDeleteTokenRange(text, end, "Backspace", [b1])).toMatchObject({ start, end });
    expect(findAtomicDeleteTokenRange(text, start + 4, "Backspace", [b1])).toMatchObject({ start, end });
    expect(findAtomicDeleteTokenRange(text, start, "Backspace", [b1])).toBeNull();
    expect(findAtomicDeleteTokenRange(text, end + 1, "Backspace", [b1])).toBeNull();

    // Delete: right before token or inside deletes atomically; right after does not
    expect(findAtomicDeleteTokenRange(text, start, "Delete", [b1])).toMatchObject({ start, end });
    expect(findAtomicDeleteTokenRange(text, start + 4, "Delete", [b1])).toMatchObject({ start, end });
    expect(findAtomicDeleteTokenRange(text, end, "Delete", [b1])).toBeNull();
    expect(findAtomicDeleteTokenRange(text, start - 1, "Delete", [b1])).toBeNull();
  });

  it("splits text into plain and pastedToken segments for overlay rendering", () => {
    const b1 = makeBlock(1, "w".repeat(1000));
    const segments = splitTextWithPastedTokens(`ask ${b1.token} now`, [b1]);
    expect(segments).toEqual([
      { kind: "text", text: "ask " },
      { kind: "pastedToken", text: b1.token, block: b1 },
      { kind: "text", text: " now" },
    ]);
  });
});
