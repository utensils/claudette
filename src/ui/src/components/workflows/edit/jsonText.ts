// Places in the text of the JSON view. Engines word a syntax error differently,
// and WebKit's says nothing about where, so the place is found here.

const SPACE = /[ \t\n\r]*/y;
/** A string: no quote, backslash or control character unless escaped. */
const STRING = /"(?:[ !#-[\]-\uffff]|\\(?:["\\/bfnrt]|u[0-9a-fA-F]{4}))*"/y;
const SCALAR = /-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?|true|false|null/y;

/** The offset of the first thing that is not JSON, or null when all of it is. */
export function syntaxErrorAt(text: string): number | null {
  let at = 0;
  const skip = () => {
    SPACE.lastIndex = at;
    SPACE.test(text);
    at = SPACE.lastIndex;
  };
  const take = (pattern: RegExp) => {
    pattern.lastIndex = at;
    if (!pattern.test(text)) return false;
    at = pattern.lastIndex;
    return true;
  };
  const symbol = (wanted: string) => {
    skip();
    if (text[at] !== wanted) return false;
    at += 1;
    return true;
  };
  /** The brackets still open, innermost last. */
  const open: string[] = [];
  const key = () => {
    skip();
    return take(STRING) && symbol(":");
  };
  for (;;) {
    // A value is due.
    skip();
    const first = text[at];
    if (first === "{" || first === "[") {
      at += 1;
      const close = first === "{" ? "}" : "]";
      if (!symbol(close)) {
        open.push(close);
        if (close === "}" && !key()) return at;
        continue;
      }
    } else if (!take(STRING) && !take(SCALAR)) return at;
    // After a value: close what ends here, then expect a comma.
    while (open.length > 0 && symbol(open[open.length - 1])) open.pop();
    if (open.length === 0) {
      skip();
      return at < text.length ? at : null;
    }
    if (!symbol(",")) return at;
    if (open[open.length - 1] === "}" && !key()) return at;
  }
}

export const lineAt = (text: string, offset: number) => text.slice(0, offset).split("\n").length;

/** The line of the key at `path`, counted through the objects around it, so
 *  that the same word elsewhere is not taken for it. */
export function lineOfPath(text: string, path: readonly string[]): number | null {
  // Strings, then brackets; what is between them does not matter here.
  const tokens = /"(?:[^"\\]|\\.)*"|[{}[\]]/g;
  const isKey = /\s*:/y;
  const around: (string | null)[] = [];
  let depth = 0;
  for (let match = tokens.exec(text); match; match = tokens.exec(text)) {
    const token = match[0];
    if (token === "{" || token === "[") {
      around[depth] = null;
      depth += 1;
    } else if (token === "}" || token === "]") depth -= 1;
    else {
      isKey.lastIndex = tokens.lastIndex;
      if (!isKey.test(text)) continue;
      around[depth - 1] = JSON.parse(token) as string;
      if (depth === path.length && path.every((part, i) => around[i] === part)) {
        return lineAt(text, match.index);
      }
    }
  }
  return null;
}

export const lineOfStep = (text: string, step: string) => lineOfPath(text, ["steps", step]);

/** `now`, typed over `was`: a textarea turns CRLF into LF, so put it back. */
export function keepLineEndings(was: string, now: string): string {
  return was.includes("\r\n") ? now.replace(/\r?\n/g, "\r\n") : now;
}
