import type { DiffHunk, DiffLine, FileStatus } from "../../client";

const SIGN: Record<DiffLine["line_type"], string> = { Context: " ", Added: "+", Removed: "-" };

/** The sign a line is drawn with; a line type from a newer host reads as context. */
export function lineSign(line: DiffLine): string {
  return SIGN[line.line_type] ?? " ";
}

const MAX_QUOTED_LINES = 80;

/** The first and last line numbers a hunk covers on the new side, else the old. */
export function hunkRange(hunk: DiffHunk): [number, number] {
  const nums = hunk.lines.map((l) => l.new_line_number ?? l.old_line_number).filter((n): n is number => typeof n === "number");
  return nums.length > 0 ? [Math.min(...nums), Math.max(...nums)] : [hunk.new_start, hunk.new_start];
}

/**
 * The chat message a Comment sends: the file and lines, the hunk as a diff
 * block, then what the person wrote. A very long hunk is cut, and says so.
 */
export function quoteHunk(path: string, hunk: DiffHunk, comment: string): string {
  const [from, to] = hunkRange(hunk);
  const lines = hunk.lines.slice(0, MAX_QUOTED_LINES).map((l) => `${lineSign(l)}${l.content}`);
  const cut = hunk.lines.length - lines.length;
  return [
    `About \`${path}\`, lines ${from}-${to}:`,
    "",
    "```diff",
    hunk.header,
    ...lines,
    ...(cut > 0 ? [`... ${cut} more lines`] : []),
    "```",
    "",
    comment.trim(),
  ].join("\n");
}

/** The name a status draws, for a file row's accessible name. */
export function statusKey(status: FileStatus): "added" | "modified" | "deleted" | "renamed" {
  if (typeof status === "object") return "renamed";
  return status === "Added" ? "added" : status === "Deleted" ? "deleted" : "modified";
}

export function splitPath(path: string): { name: string; dir: string } {
  const i = path.lastIndexOf("/");
  return i < 0 ? { name: path, dir: "" } : { name: path.slice(i + 1), dir: path.slice(0, i) };
}
