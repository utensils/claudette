/**
 * Best-effort repair of a block body that is almost JSON: the slips agents
 * make when writing a long one-line object by hand. It fixes only bracket
 * structure, never values:
 *
 * - a closer that skips an open bracket (`["a"},` → `["a"]},`) gets the
 *   missing closers inserted before it;
 * - brackets still open at the end are closed;
 * - a trailing comma before a closer is dropped.
 *
 * Returns the repaired text, or null when it cannot repair it (an unterminated
 * string, a closer with no opener, or nothing to change). The result is only
 * a candidate: the caller still parses and validates it.
 */
export function repairJson(text: string): string | null {
  const stack: ("}" | "]")[] = [];
  let out = "";
  let inString = false;
  let escaped = false;
  let changed = false;

  for (const ch of text) {
    if (inString) {
      out += ch;
      if (escaped) escaped = false;
      else if (ch === "\\") escaped = true;
      else if (ch === '"') inString = false;
      continue;
    }
    if (ch === '"') {
      inString = true;
      out += ch;
    } else if (ch === "{") {
      stack.push("}");
      out += ch;
    } else if (ch === "[") {
      stack.push("]");
      out += ch;
    } else if (ch === "}" || ch === "]") {
      if (!stack.includes(ch)) return null;
      out = dropTrailingComma(out, () => (changed = true));
      while (stack[stack.length - 1] !== ch) {
        out += stack.pop();
        changed = true;
      }
      stack.pop();
      out += ch;
    } else {
      out += ch;
    }
  }
  if (inString) return null;
  while (stack.length > 0) {
    out = dropTrailingComma(out, () => (changed = true));
    out += stack.pop();
    changed = true;
  }
  return changed ? out : null;
}

function dropTrailingComma(out: string, onDrop: () => void): string {
  const trimmed = out.trimEnd();
  if (!trimmed.endsWith(",")) return out;
  onDrop();
  return trimmed.slice(0, -1);
}
