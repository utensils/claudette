---
applyTo: "kit/**"
---

`kit/` is the block kit: the `cd-*` custom elements agent-written documents use, built with Vite into one file (`kit/dist/blocks.js`) that the desktop app embeds. It is TypeScript in strict mode, tested with Vitest. Do not use `any`; read the actual type definitions before constructing fixtures. See `kit/AGENTS.md`.

Nothing under `kit/src/components/blocks/` may import an app, store or i18n module (`hostAgnostic.test.ts`). Shared inputs are `assets/ui/` (theme tokens, strings, glyphs), `src/documents/guide/theme.css` and `src/tests/fixtures/`.

The block names and attributes are a contract: documents agents already wrote must keep rendering.

Colors come from CSS custom properties, usually `var(--token-name)` or `rgba(var(--token-rgb), alpha)`. Do not add raw hex/rgb/rgba literals.

After changing `../assets/ui/glyphs.json`, run `bun run gen:glyphs`.

Prefer logic tests for behavior. For changes, run `make typecheck test-kit kit`; tests passing alone is not enough.

Do not update `bun.lock` unless dependency changes are intentional. Use Bun commands, not npm or yarn.
