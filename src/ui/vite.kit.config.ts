import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { defineConfig, type Plugin } from 'vite'
import react from '@vitejs/plugin-react'
import { kitStrings } from './src/components/blocks/elements/translate'
import { coralFromAppTheme } from './src/components/blocks/elements/shadowStyles'

// The documents' block kit: the shared block components as eleven custom
// elements in one self-contained `dist-kit/blocks.js` (rich blocks D3, D12),
// served by the doc scheme as `claudette-doc://kit/blocks.js` and inlined
// into exports. `bun run build:kit` builds it and then runs
// `scripts/check-kit.mjs` on the result. The app's own build
// (`vite.config.ts`, `bun run build`) is unchanged.
//
// - One file: library mode, IIFE, no code splitting, no public dir.
// - CSS: library mode writes the CSS modules' output as a separate file.
//   `inlineKitCss` moves it into the script in place of the
//   `"__CLAUDETTE_KIT_CSS__"` placeholder and drops the file. The class maps
//   are untouched (`?inline` would lose them); the elements put the text in
//   their shadow roots.
// - React: library mode leaves `process.env.NODE_ENV` for the consumer, so it
//   is defined here, which also drops React's development build.

const here = import.meta.dirname
const read = (path: string) => readFileSync(resolve(here, path), 'utf8')

const CSS_PLACEHOLDER = /(["'`])__CLAUDETTE_KIT_CSS__\1/g

function inlineKitCss(): Plugin {
  return {
    name: 'claudette-inline-kit-css',
    enforce: 'post',
    generateBundle(_options, bundle) {
      const cssFiles = Object.keys(bundle).filter((f) => f.endsWith('.css'))
      const css = cssFiles
        .map((f) => {
          const asset = bundle[f]
          if (asset.type !== 'asset') throw new Error(`${f} is not an asset`)
          return typeof asset.source === 'string' ? asset.source : new TextDecoder().decode(asset.source)
        })
        .join('\n')
      for (const f of cssFiles) delete bundle[f]
      if (!css.trim()) throw new Error('the kit build produced no CSS')
      const chunks = Object.values(bundle).filter((c) => c.type === 'chunk')
      if (chunks.length !== 1) throw new Error(`the kit must be one file, got ${chunks.length}`)
      const chunk = chunks[0]
      const hits = chunk.code.match(CSS_PLACEHOLDER)?.length ?? 0
      if (hits !== 1) throw new Error(`expected one CSS placeholder in the kit, found ${hits}`)
      // `<` escaped so nothing in the CSS can close an inlining <script>.
      const literal = JSON.stringify(css).replace(/</g, '\\u003c')
      chunk.code = chunk.code.replace(CSS_PLACEHOLDER, () => literal)
    },
  }
}

export default defineConfig({
  plugins: [react(), inlineKitCss()],
  publicDir: false,
  define: {
    'process.env.NODE_ENV': JSON.stringify('production'),
    __CLAUDETTE_KIT_THEME__: JSON.stringify({
      documentTheme: read('../documents/guide/theme.css'),
      coral: coralFromAppTheme(read('src/styles/theme.css')),
    }),
    __CLAUDETTE_KIT_STRINGS__: JSON.stringify(kitStrings(JSON.parse(read('src/locales/en/chat.json')))),
  },
  build: {
    outDir: 'dist-kit',
    emptyOutDir: true,
    sourcemap: false,
    copyPublicDir: false,
    cssCodeSplit: false,
    lib: {
      entry: resolve(here, 'src/components/blocks/elements/kitEntry.ts'),
      name: 'ClaudetteBlockKit',
      formats: ['iife'],
      fileName: () => 'blocks.js',
      cssFileName: 'blocks',
    },
  },
})
