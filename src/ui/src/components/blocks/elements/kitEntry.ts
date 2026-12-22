/**
 * Entry of the documents' block kit (`bun run build:kit` → `dist-kit/blocks.js`,
 * served as `claudette-doc://kit/blocks.js`). Defines the eleven `cd-*`
 * elements. The build (`vite.kit.config.ts`) fills the three constants:
 * the kit's CSS replaces the CSS placeholder after bundling, and the theme
 * and strings are compile-time constants.
 */
import { defineBlockElements } from "./defineBlockElements";
import type { KitTheme } from "./shadowStyles";

declare const __CLAUDETTE_KIT_THEME__: KitTheme;
declare const __CLAUDETTE_KIT_STRINGS__: Record<string, string>;

/** Replaced with the kit's CSS by the build; see `vite.kit.config.ts`. */
const KIT_CSS = "__CLAUDETTE_KIT_CSS__";

defineBlockElements(window.customElements, {
  css: KIT_CSS,
  theme: __CLAUDETTE_KIT_THEME__,
  strings: __CLAUDETTE_KIT_STRINGS__,
});
