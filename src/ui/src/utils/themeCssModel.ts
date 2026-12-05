// A small model of how theme.css resolves custom properties on <html>, for
// tests that check derived tokens and contrast without a browser.
//
// It understands only what theme.css uses for its token rules: the `:root`
// block, `[data-theme="…"]` blocks, the derived-token rule
// (`:root:where(:not([data-theme="default-dark"]))`) and the
// `:root[data-user-theme]` rules, with their specificity and source order,
// plus inline custom properties (user JSON themes). Colour values may be
// hex, the rgb and rgba functions, `transparent`, var() and `color-mix(in srgb, …)`.
// Anything else throws, so a new construct can't silently pass a test.
//
// Test-only: nothing in the app imports this.

export type Rgba = [number, number, number, number];

interface Rule {
  selectors: string[];
  decls: Record<string, string>;
  order: number;
}

export interface ResolveOptions {
  /** The `data-theme` attribute value. */
  theme: string;
  /** Set when a user JSON / Base16 theme is applied (`data-user-theme`). */
  userScheme?: "dark" | "light";
  /** Inline custom properties (user theme colours), keyed without `--`. */
  inline?: Record<string, string>;
}

function stripComments(css: string): string {
  return css.replace(/\/\*[\s\S]*?\*\//g, "");
}

function splitTopLevel(s: string, sep = ","): string[] {
  const out: string[] = [];
  let depth = 0;
  let cur = "";
  for (const ch of s) {
    if (ch === "(") depth++;
    if (ch === ")") depth--;
    if (ch === sep && depth === 0) {
      out.push(cur);
      cur = "";
    } else {
      cur += ch;
    }
  }
  out.push(cur);
  return out.map((p) => p.trim());
}

/** Top-level token rules in source order (rules with no nested braces). */
export function parseThemeCss(css: string): Rule[] {
  const rules: Rule[] = [];
  const re = /([^{}]+)\{([^{}]*)\}/g;
  let m: RegExpExecArray | null;
  let order = 0;
  const src = stripComments(css);
  while ((m = re.exec(src)) !== null) {
    const selectors = splitTopLevel(m[1].trim());
    if (!selectors.some((s) => s.startsWith(":root") || s.startsWith("[data-theme="))) continue;
    const decls: Record<string, string> = {};
    for (const d of m[2].matchAll(/--([a-z0-9-]+)\s*:\s*([^;]+);/gi)) {
      decls[d[1]] = d[2].trim();
    }
    rules.push({ selectors, decls, order: order++ });
  }
  return rules;
}

/** Specificity (as a single comparable number) if the selector matches. */
function matchSelector(selector: string, opts: ResolveOptions): number | null {
  if (selector === ":root") return 10;
  if (selector === ':root:where(:not([data-theme="default-dark"]))') {
    return opts.theme !== "default-dark" ? 10 : null;
  }
  if (selector === ":root[data-user-theme]") return opts.userScheme ? 20 : null;
  const user = /^:root\[data-user-theme="(dark|light)"\]$/.exec(selector);
  if (user) return opts.userScheme === user[1] ? 20 : null;
  const theme = /^\[data-theme="([a-z0-9-]+)"\]$/.exec(selector);
  if (theme) return opts.theme === theme[1] ? 10 : null;
  if (selector.startsWith(":root") || selector.startsWith("[data-theme=")) {
    throw new Error(`themeCssModel: unsupported token selector ${selector}`);
  }
  return null;
}

/** The custom properties on <html> for a theme, after the cascade. */
export function resolveTokens(css: string, opts: ResolveOptions): Record<string, string> {
  const matched: { spec: number; order: number; decls: Record<string, string> }[] = [];
  for (const rule of parseThemeCss(css)) {
    let best: number | null = null;
    for (const s of rule.selectors) {
      const spec = matchSelector(s, opts);
      if (spec != null && (best == null || spec > best)) best = spec;
    }
    if (best != null) matched.push({ spec: best, order: rule.order, decls: rule.decls });
  }
  matched.sort((a, b) => a.spec - b.spec || a.order - b.order);
  const env: Record<string, string> = {};
  for (const r of matched) Object.assign(env, r.decls);
  Object.assign(env, opts.inline ?? {});
  return env;
}

function parseLiteral(v: string): Rgba {
  if (v === "transparent") return [0, 0, 0, 0];
  if (v.startsWith("#")) {
    let h = v.slice(1);
    if (h.length === 3 || h.length === 4) h = [...h].map((c) => c + c).join("");
    if (!/^[0-9a-f]{6}([0-9a-f]{2})?$/i.test(h)) throw new Error(`bad hex ${v}`);
    const n = (i: number) => parseInt(h.slice(i, i + 2), 16);
    return [n(0), n(2), n(4), h.length === 8 ? n(6) / 255 : 1];
  }
  const fn = /^rgba?\(([^)]*)\)$/.exec(v);
  if (fn) {
    const p = fn[1].split(/[\s,/]+/).filter(Boolean).map(Number);
    return [p[0], p[1], p[2], p.length > 3 ? p[3] : 1];
  }
  throw new Error(`themeCssModel: unsupported colour ${v}`);
}

/** Evaluate a colour value against resolved tokens. */
export function evalColor(value: string, env: Record<string, string>, depth = 0): Rgba {
  if (depth > 32) throw new Error("themeCssModel: var() cycle");
  const v = value.trim();
  const ref = /^var\(--([a-z0-9-]+)\s*(?:,\s*([\s\S]*))?\)$/i.exec(v);
  if (ref) {
    if (ref[1] in env) return evalColor(env[ref[1]], env, depth + 1);
    if (ref[2] != null) return evalColor(ref[2], env, depth + 1);
    throw new Error(`themeCssModel: --${ref[1]} is not defined`);
  }
  const mix = /^color-mix\(\s*in srgb\s*,([\s\S]*)\)$/i.exec(v);
  if (mix) {
    const parts = splitTopLevel(mix[1]).map((part) => {
      const pct = /\s(\d+(?:\.\d+)?)%$/.exec(part);
      return pct
        ? { color: part.slice(0, pct.index).trim(), pct: Number(pct[1]) }
        : { color: part, pct: null as number | null };
    });
    if (parts.length !== 2) throw new Error(`themeCssModel: bad color-mix ${v}`);
    let [p1, p2] = [parts[0].pct, parts[1].pct];
    if (p1 == null && p2 == null) p1 = p2 = 50;
    else if (p1 == null) p1 = 100 - (p2 as number);
    else if (p2 == null) p2 = 100 - p1;
    const total = (p1 as number) + (p2 as number);
    const w1 = (p1 as number) / total;
    const w2 = (p2 as number) / total;
    const a = evalColor(parts[0].color, env, depth + 1);
    const b = evalColor(parts[1].color, env, depth + 1);
    const alpha = a[3] * w1 + b[3] * w2;
    const scale = Math.min(total, 100) / 100;
    if (alpha === 0) return [0, 0, 0, 0];
    const ch = (i: number) => (a[i] * a[3] * w1 + b[i] * b[3] * w2) / alpha;
    return [ch(0), ch(1), ch(2), alpha * scale];
  }
  return parseLiteral(v);
}

/** Composite a (possibly translucent) colour over an opaque background. */
export function over(fg: Rgba, bg: Rgba): Rgba {
  const a = fg[3];
  return [fg[0] * a + bg[0] * (1 - a), fg[1] * a + bg[1] * (1 - a), fg[2] * a + bg[2] * (1 - a), 1];
}

function luminance(c: Rgba): number {
  const f = (x: number) => {
    const s = x / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2]);
}

/** WCAG contrast ratio of two opaque colours. */
export function contrast(a: Rgba, b: Rgba): number {
  const la = luminance(a);
  const lb = luminance(b);
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}

/** Built-in theme ids, in source order, from the `[data-theme]` blocks. */
export function builtinThemeIds(css: string): string[] {
  const ids = ["default-dark"];
  for (const m of stripComments(css).matchAll(/\[data-theme="([a-z0-9-]+)"\]\s*\{/g)) {
    if (!ids.includes(m[1])) ids.push(m[1]);
  }
  return ids;
}
