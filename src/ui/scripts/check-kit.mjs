#!/usr/bin/env node
// Checks the built documents block kit (`dist-kit/blocks.js`, from
// `vite.kit.config.ts`) and fails the build when it breaks a rule of the
// document frame (rich blocks D3, #1219):
//
// - one file, defining all eleven `cd-*` elements;
// - nothing from the app that needs Tauri, the store or i18next (the frame
//   has no IPC), no React development build;
// - no eval, `new Function`, dynamic import or network API;
// - safe to inline in a <script> (no `</script`, no `<!--`);
// - every CSS variable it reads is defined in it (declared, or set from JS).
//
// Prints the size raw and gzipped.

import { readFileSync, readdirSync } from "node:fs";
import { gzipSync } from "node:zlib";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const dir = resolve(here, "../dist-kit");
const path = resolve(dir, "blocks.js");
const problems = [];

const files = readdirSync(dir);
if (files.length !== 1 || files[0] !== "blocks.js") problems.push(`dist-kit holds ${files.join(", ")}, expected only blocks.js`);

const kit = readFileSync(path, "utf8");
const lower = kit.toLowerCase();

const TAGS = ["callout", "choice", "decision", "plan", "compare", "annotate", "code", "metrics", "chart", "table", "status"];
for (const tag of TAGS) {
  // The minifier may quote with ", ' or a backtick.
  if (!new RegExp(`(["'\`])cd-${tag}\\1`).test(kit)) problems.push(`does not name cd-${tag}`);
}

const FORBIDDEN = [
  ["@tauri-apps", "a Tauri package"],
  ["__TAURI", "Tauri internals"],
  ["ipc.localhost", "Tauri IPC"],
  ["i18next", "i18next"],
  ["zustand", "the store"],
  ["useAppStore", "the store"],
  ["__CLAUDETTE_KIT_CSS__", "the unfilled CSS placeholder"],
  ["process.env", "an unreplaced process.env"],
  ["react-dom.development", "React's development build"],
  ["</script", "a `</script` (would end an inlined script)"],
  ["<!--", "a `<!--` (changes how an inlined script is tokenized)"],
];
for (const [needle, what] of FORBIDDEN) {
  if (lower.includes(needle.toLowerCase())) problems.push(`contains ${what}: ${needle}`);
}

const FORBIDDEN_CODE = [
  [/\beval\s*\(/, "eval("],
  [/\bnew\s+Function\s*\(/, "new Function("],
  [/\bimport\s*\(/, "dynamic import("],
  [/\bfetch\s*\(/, "fetch("],
  [/\bXMLHttpRequest\b/, "XMLHttpRequest"],
  [/\bWebSocket\b/, "WebSocket"],
  [/\bEventSource\b/, "EventSource"],
  [/\bsendBeacon\b/, "sendBeacon"],
  [/\bimportScripts\b/, "importScripts"],
];
for (const [re, what] of FORBIDDEN_CODE) {
  if (re.test(kit)) problems.push(`uses ${what}`);
}

// Every var(--x) must be defined: `--x:` declared in the CSS, or `"--x"` set
// from JS (inline style custom properties). Names ending in `-` are the
// token map's templates (`var(--cd-${name}, ...)`), checked through the
// names they build, which the theme declares.
const used = new Set(
  [...kit.matchAll(/var\(\s*(--[A-Za-z0-9_-]+)/g)].map((m) => m[1]).filter((n) => !n.endsWith("-")),
);
for (const name of used) {
  const declared = kit.includes(`${name}:`) || kit.includes(`"${name}"`) || kit.includes(`'${name}'`);
  if (!declared) problems.push(`reads ${name}, which nothing defines`);
}

const raw = Buffer.byteLength(kit);
const gz = gzipSync(kit).length;
console.log(`dist-kit/blocks.js: ${(raw / 1024).toFixed(1)} KiB raw, ${(gz / 1024).toFixed(1)} KiB gzipped`);

if (problems.length) {
  console.error("The documents block kit failed its checks:");
  for (const p of problems) console.error(`  - ${p}`);
  process.exit(1);
}
