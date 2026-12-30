// Test helper: read the desktop front end's source so drift tests can compare.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const desktop = resolve(__dirname, "../../../ui/src");

export function readDesktop(relative: string): string {
  return readFileSync(resolve(desktop, relative), "utf8");
}

/** The declarations of the first `:root { ... }` block, as name -> value. */
export function rootTokens(css: string): Map<string, string> {
  const start = css.indexOf(":root");
  const open = css.indexOf("{", start);
  let depth = 0;
  let end = open;
  for (let i = open; i < css.length; i++) {
    if (css[i] === "{") depth++;
    if (css[i] === "}" && --depth === 0) {
      end = i;
      break;
    }
  }
  const body = css.slice(open + 1, end).replace(/\/\*[\s\S]*?\*\//g, "");
  const tokens = new Map<string, string>();
  for (const m of body.matchAll(/(--[a-z0-9-]+)\s*:\s*([^;]+);/g)) tokens.set(m[1], m[2].trim());
  return tokens;
}
