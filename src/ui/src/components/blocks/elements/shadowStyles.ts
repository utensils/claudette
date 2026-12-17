/**
 * The stylesheet inside every `cd-*` element's shadow root:
 *
 * 1. Defaults for the document theme: the guide's `theme.css` with `:root`
 *    read as `:host` and every `--cd-x` renamed `--cd-kit-x`, so a page that
 *    never pasted the theme still draws themed blocks in light and dark.
 * 2. The app tokens the kit's CSS modules use, each mapped onto a document
 *    token: `--text-muted: var(--cd-muted, var(--cd-kit-muted))`. A page that
 *    did paste (or tune) the theme wins, because its `--cd-*` values inherit
 *    into the shadow root; app-named variables a page sets do not, because
 *    the map redeclares every one of them on the host.
 * 3. A small base (what the app's global stylesheet gives the kit in chat).
 * 4. The kit's own CSS modules.
 *
 * Coral (D8): only the recommended Choose button and the visible plan step.
 * It is kit-private (not a document token), taken from the app's default
 * light and dark accent at build time. Every other mark the app draws in
 * coral (chart highlight, running status, links, focus) uses the
 * document's primary colour.
 */

/** The app's coral for one mode, as `--accent-primary`, `--accent-dim` and
 *  `--on-accent` in `styles/theme.css`. */
export interface Coral {
  accent: string;
  dim: string;
  on: string;
}

export interface KitTheme {
  /** `src/documents/guide/theme.css` as written. */
  documentTheme: string;
  coral: { light: Coral; dark: Coral };
}

const cd = (name: string) => `var(--cd-${name}, var(--cd-kit-${name}))`;
const wash = (name: string, percent: number) => `color-mix(in srgb, ${cd(name)} ${percent}%, transparent)`;

/** Every app token the kit's CSS reads, onto document tokens or plain
 *  values. `scripts/check-kit.mjs` fails the build if the built kit uses a
 *  variable that nothing defines. */
export const TOKEN_MAP: Readonly<Record<string, string>> = {
  // Text and surfaces
  "--text-primary": cd("text"),
  "--text-muted": cd("muted"),
  "--text-dim": cd("muted"),
  "--text-faint": cd("muted"),
  "--text-separator": cd("border"),
  "--surface-raised": cd("surface"),
  "--surface-overlay": cd("surface"),
  "--border-subtle": cd("border"),
  "--hover-bg": wash("text", 6),
  "--hover-bg-subtle": wash("text", 4),
  "--edge-highlight": "none",
  "--shadow-md": `0 4px 12px ${wash("text", 18)}`,
  "--focus-ring": cd("primary"),
  "--accent-text": cd("primary"),
  // Data
  "--data-track": cd("border"),
  "--data-base": cd("muted"),
  "--data-highlight": cd("primary"),
  // Meaning (each also carries a glyph and a word)
  "--accent-info": cd("primary"),
  "--accent-warning": cd("warning"),
  "--accent-error": cd("danger"),
  "--status-stopped": cd("danger"),
  "--status-running": cd("primary"),
  "--status-waiting": cd("success"),
  "--badge-done": cd("success"),
  "--badge-plan": cd("primary"),
  "--badge-ask": cd("warning"),
  "--diff-added-text": cd("success"),
  "--diff-removed-text": cd("danger"),
  "--diff-added-bg": wash("success", 12),
  "--diff-removed-bg": wash("danger", 12),
  "--diff-line-number": cd("muted"),
  // Coral, kit-private (D8)
  "--accent-primary": "var(--cd-kit-coral)",
  "--accent-dim": "var(--cd-kit-coral-dim)",
  "--on-accent": "var(--cd-kit-on-coral)",
  // Type and shape (the app's values)
  "--font-mono": cd("font-mono"),
  "--space-1": "4px",
  "--space-2": "8px",
  "--space-3": "12px",
  "--space-4": "16px",
  "--radius-xs": "3px",
  "--radius-sm": "4px",
  "--radius-md": "6px",
  "--radius-lg": "8px",
  "--radius-pill": "999px",
  "--type-micro-size": "11px",
  "--type-micro-lh": "14px",
  "--type-micro-weight": "500",
  "--type-caption-size": "12px",
  "--type-caption-lh": "16px",
  "--type-caption-weight": "500",
  "--type-body-size": "13px",
  "--type-body-lh": "20px",
  "--type-body-strong-weight": "500",
  "--type-title-size": "15px",
  "--type-title-lh": "22px",
  "--type-title-weight": "600",
  "--type-code-size": "12.5px",
  "--type-code-lh": "20px",
  "--type-meta-size": "11.5px",
  "--type-meta-lh": "16px",
  "--ease-out-quick": "cubic-bezier(0.22, 1, 0.36, 1)",
  "--pulse-step": "140ms",
};

/** The guide theme with `:root` as `:host` and `--cd-` as `--cd-kit-`. */
export function themeDefaults(documentTheme: string): string {
  return documentTheme.replace(/:root\b/g, ":host").replace(/--cd-/g, "--cd-kit-");
}

function coralBlock({ accent, dim, on }: Coral): string {
  return `--cd-kit-coral: ${accent}; --cd-kit-coral-dim: ${dim}; --cd-kit-on-coral: ${on};`;
}

const BASE = `
:host {
  all: initial;
  display: block;
  font-family: ${cd("font-sans")};
  font-size: var(--type-body-size);
  line-height: var(--type-body-lh);
  color: var(--text-primary);
  -webkit-font-smoothing: antialiased;
  text-align: start;
}
:host([hidden]) { display: none; }
/* Coral marks the plan's visible step and nothing else in a document. */
:host(cd-plan) { --data-highlight: var(--accent-primary); }
*, *::before, *::after { margin: 0; padding: 0; box-sizing: border-box; }
code, pre, kbd, samp {
  font-family: var(--font-mono);
  font-size: var(--type-code-size);
  line-height: var(--type-code-lh);
}
button, input, select, textarea { font-family: inherit; font-size: inherit; }
pre[data-cd-source] {
  overflow-x: auto;
  padding: var(--space-3);
  white-space: pre;
  color: var(--text-primary);
}
`;

/** The whole shadow stylesheet for `kitCss` (the kit's CSS modules). */
export function shadowStylesheet(kitCss: string, theme: KitTheme): string {
  const map = Object.entries(TOKEN_MAP)
    .map(([name, value]) => `  ${name}: ${value};`)
    .join("\n");
  return [
    themeDefaults(theme.documentTheme),
    `:host { ${coralBlock(theme.coral.light)} }`,
    `@media (prefers-color-scheme: dark) { :host { ${coralBlock(theme.coral.dark)} } }`,
    `:host {\n${map}\n}`,
    BASE,
    kitCss,
  ].join("\n");
}

/** One custom property's value from the first rule whose selector is
 *  exactly `selector` in `css`, or null. */
export function tokenIn(css: string, selector: string, name: string): string | null {
  const at = css.indexOf(`${selector} {`);
  if (at < 0) return null;
  const body = css.slice(at, css.indexOf("}", at));
  const m = body.match(new RegExp(`${name.replace(/[-]/g, "\\-")}\\s*:\\s*([^;]+);`));
  return m ? m[1].trim() : null;
}

/** The app's default dark (`:root`) and default light coral from the app
 *  stylesheet, for the kit build. Throws when one is missing, so the build
 *  fails rather than drawing no coral. */
export function coralFromAppTheme(appTheme: string): KitTheme["coral"] {
  const pick = (selector: string): Coral => {
    const get = (name: string) => {
      const v = tokenIn(appTheme, selector, name);
      if (!v || !v.startsWith("#")) throw new Error(`${name} under ${selector} is not a hex colour in the app theme`);
      return v;
    };
    return { accent: get("--accent-primary"), dim: get("--accent-dim"), on: get("--on-accent") };
  };
  return { dark: pick(":root"), light: pick('[data-theme="default-light"]') };
}
