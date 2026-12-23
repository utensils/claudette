# Documents block kit

The `cd-*` custom elements agent-written documents use, built into one file
(`dist/blocks.js`) that `claudette-egui` embeds. Use `bun`, never npm.

```bash
bun install --frozen-lockfile
bun run build        # vite build, then scripts/check-kit.mjs
bun run test         # block parsers, elements, glyph rules
bun run typecheck
bun run gen:glyphs   # after editing ../assets/ui/glyphs.json
```

Shared inputs: `../assets/ui/` (theme tokens, strings, glyphs),
`../src/documents/guide/theme.css` and `../src/tests/fixtures/`. Nothing under
`src/components/blocks/` may import an app, store or i18n module
(`hostAgnostic.test.ts`).
