#!/usr/bin/env node
// Enforce the design-system rule the desktop enforces (src/ui/scripts/
// check-css-tokens.mjs), for ui-mobile: stylesheets, TSX and TS reference
// tokens (`var(--*)`), never raw hex or rgb()/hsl() literals. The only file
// allowed to hold raw colour values is src/design/theme.css.
//
// Differences from the desktop script:
//   * plain `.css` files are scanned too (this package has no `.module`-only rule);
//   * LEGACY_FILES lists stylesheets exempt from the rule; it is empty now
//     that the old screens (and src/styles.css) are gone. Do not extend it;
//   * comment lines are skipped, so issue references like `(#1122)` are not
//     mistaken for a short hex colour.
//
// Runs from src/ui-mobile. Exits non-zero with a report when violations exist.

import { readdirSync, readFileSync } from "node:fs";
import { dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "..");
const scanRoot = resolve(root, "src");

const EXTENSIONS = [".css", ".tsx", ".ts"];
const THEME_FILE = "src/design/theme.css";
// Written before the design system; replaced by item D. Exact files only.
const LEGACY_FILES = new Set([]);

const HEX_RE = /#([0-9a-fA-F]{3,4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})\b/;
const FUNC_RE = /\b(rgba?|hsla?)\(/;
// `rgba(var(--x-rgb), a)`: alpha over a token's channel triplet.
const FUNC_TOKEN_RE = /\b(rgba?|hsla?)\(\s*var\(--[a-z0-9-]+-rgb\)/;
// `&#9654;` numeric entity in JSX text.
const ENTITY_RE = /&#[0-9]+;/;

function* walk(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === "node_modules") continue;
    const path = join(dir, entry.name);
    if (entry.isDirectory()) yield* walk(path);
    else if (EXTENSIONS.some((e) => entry.name.endsWith(e))) yield path;
  }
}

const isComment = (line) => /^\s*(\/\/|\/\*|\*)/.test(line);

const hits = [];
for (const abs of walk(scanRoot)) {
  const rel = relative(root, abs).split(sep).join("/");
  if (rel === THEME_FILE || LEGACY_FILES.has(rel)) continue;
  const lines = readFileSync(abs, "utf8").split(/\r?\n/);
  lines.forEach((line, i) => {
    if (isComment(line)) return;
    const hex = HEX_RE.test(line) && !ENTITY_RE.test(line);
    const func = FUNC_RE.test(line) && !FUNC_TOKEN_RE.test(line);
    if (hex || func) hits.push(`${rel}:${i + 1}:${line.trim()}`);
  });
}

if (hits.length > 0) {
  console.error("ERROR: raw colour literals found outside src/design/theme.css:");
  for (const hit of hits) console.error(hit);
  console.error("\nDefine the colour as a token in src/design/theme.css and use var(--token).");
  process.exit(1);
}
console.log("Design-system token check passed.");
