/** Longest a one-line activity keeps; the full text stays in the element's title. */
const ONE_LINE_MAX = 200;

/**
 * A tool's activity text as one line: whitespace and newlines collapse to
 * single spaces (a Bash heredoc becomes one run of text) and a very long line
 * is cut with an ellipsis. Callers clamp the rest with CSS and keep the full
 * text in `title`.
 */
export function oneLine(text: string, max = ONE_LINE_MAX): string {
  const flat = text.replace(/\s+/g, " ").trim();
  return flat.length > max ? `${flat.slice(0, max - 1)}…` : flat;
}
