import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative, resolve, sep } from "node:path";
import { describe, expect, it } from "vitest";

/**
 * The kit is bundled for a sandboxed document frame with no Tauri, no store
 * and no i18n instance, so nothing reachable from it may use them. ESLint
 * checks the direct imports but CI does not run ESLint; this walks every
 * file under components/blocks/ and follows relative imports transitively
 * (side-effect imports, re-exports, dynamic imports and index files too).
 */
const SRC = resolve(__dirname, "../..");
const KIT = __dirname;

const FORBIDDEN: Array<[string, (rel: string) => boolean]> = [
  ["i18n", (r) => r === "i18n" || r.startsWith("i18n/") || r.startsWith("i18n.")],
  ["services/tauri", (r) => r.startsWith("services/tauri")],
  ["the store", (r) => r.startsWith("stores/")],
  ["StreamingContext", (r) => r.includes("StreamingContext")],
  ["components/chat", (r) => r.startsWith("components/chat/")],
];
const FORBIDDEN_PACKAGES = [/^react-i18next$/, /^i18next/, /^@tauri-apps\//];

function walk(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const full = join(dir, name);
    return statSync(full).isDirectory() ? walk(full) : [full];
  });
}

const isSource = (f: string) => /\.tsx?$/.test(f) && !/\.test\.tsx?$/.test(f);

/** Specifiers a module loads at runtime (`import type` is erased, so skipped). */
export function runtimeSpecifiers(text: string): string[] {
  const out: string[] = [];
  const patterns = [
    /(?:^|\n)\s*import\s+(?!type\b)(?:[^"';]*?\sfrom\s+)?["']([^"']+)["']/g,
    /(?:^|\n)\s*export\s+(?!type\b)[^"';]*?\sfrom\s+["']([^"']+)["']/g,
    /\bimport\(\s*["']([^"']+)["']\s*\)/g,
  ];
  for (const re of patterns) for (const m of text.matchAll(re)) out.push(m[1]);
  return out;
}

function resolveRelative(from: string, spec: string): string | null {
  const base = resolve(dirname(from), spec);
  for (const candidate of [base, `${base}.ts`, `${base}.tsx`, join(base, "index.ts"), join(base, "index.tsx")]) {
    if (existsSync(candidate) && statSync(candidate).isFile()) return candidate;
  }
  return null;
}

/** Every violation reachable from `roots`, as "chain: reason" strings. */
export function violations(roots: string[], read: (f: string) => string = (f) => readFileSync(f, "utf8")): string[] {
  const found: string[] = [];
  const seen = new Set<string>();
  const queue: Array<{ file: string; chain: string[] }> = roots.map((file) => ({ file, chain: [relative(SRC, file)] }));
  while (queue.length) {
    const { file, chain } = queue.shift()!;
    if (seen.has(file)) continue;
    seen.add(file);
    for (const spec of runtimeSpecifiers(read(file))) {
      if (FORBIDDEN_PACKAGES.some((p) => p.test(spec))) {
        found.push(`${chain.join(" -> ")} imports ${spec}`);
        continue;
      }
      if (!spec.startsWith(".")) continue;
      const target = resolveRelative(file, spec) ?? resolve(dirname(file), spec);
      const rel = relative(SRC, target).split(sep).join("/");
      const bad = FORBIDDEN.find(([, test]) => test(rel));
      if (bad) {
        found.push(`${chain.join(" -> ")} imports ${bad[0]} (${rel})`);
        continue;
      }
      if (/\.tsx?$/.test(target) && existsSync(target)) queue.push({ file: target, chain: [...chain, rel] });
    }
  }
  return found;
}

describe("the block kit is host-agnostic", () => {
  const roots = walk(KIT).filter(isSource);

  it("walks the whole kit", () => {
    expect(roots.length).toBeGreaterThan(20);
  });

  it("reaches nothing from the app, directly or transitively", () => {
    expect(violations(roots)).toEqual([]);
  });

  it("catches a forbidden import hidden behind another module", () => {
    const entry = join(KIT, "BlockView.tsx");
    const helper = join(KIT, "format.ts");
    const fake = (f: string): string =>
      f === entry
        ? 'import "./format";\nexport {};'
        : f === helper
          ? 'import "../../i18n";\nexport {};'
          : "";
    expect(violations([entry], fake)).toEqual([
      "components/blocks/BlockView.tsx -> components/blocks/format.ts imports i18n (i18n.ts)",
    ]);
    const viaStore: (f: string) => string = (f) => (f === entry ? 'import { useAppStore } from "../../stores/useAppStore";' : "");
    expect(violations([entry], viaStore)).toHaveLength(1);
  });

  it("imports from ui only the leaf components that carry no i18n", () => {
    const allowed = new Set(["Icon", "AgentStatusGlyph", "LoadingLabelView"]);
    for (const file of roots) {
      for (const m of readFileSync(file, "utf8").matchAll(/from\s+["']\.\.\/ui\/([A-Za-z]+)["']/g)) {
        expect(allowed.has(m[1]), `${file} imports ui/${m[1]}`).toBe(true);
      }
    }
  });
});
