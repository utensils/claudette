import js from '@eslint/js'
import globals from 'globals'
import reactHooks from 'eslint-plugin-react-hooks'
import reactRefresh from 'eslint-plugin-react-refresh'
import tseslint from 'typescript-eslint'
import { defineConfig, globalIgnores } from 'eslint/config'

export default defineConfig([
  globalIgnores(['dist', 'dist-kit']),
  {
    files: ['**/*.{ts,tsx}'],
    extends: [
      js.configs.recommended,
      tseslint.configs.recommended,
      reactHooks.configs.flat.recommended,
      reactRefresh.configs.vite,
    ],
    languageOptions: {
      ecmaVersion: 2020,
      globals: globals.browser,
    },
    rules: {
      // The current codebase predates the stricter React compiler lint rules
      // bundled into recent eslint-plugin-react-hooks releases. Keep CI focused
      // on the established rules until those patterns are migrated deliberately.
      'react-hooks/immutability': 'off',
      'react-hooks/purity': 'off',
      'react-hooks/refs': 'off',
      'react-hooks/set-state-in-effect': 'off',
      'react-refresh/only-export-components': 'off',
      // Allow the idiomatic `const { [key]: _, ...rest } = obj` pattern for
      // destructure-and-drop, plus `_arg` for intentionally unused params.
      '@typescript-eslint/no-unused-vars': [
        'error',
        {
          argsIgnorePattern: '^_',
          varsIgnorePattern: '^_',
          caughtErrorsIgnorePattern: '^_',
          destructuredArrayIgnorePattern: '^_',
        },
      ],
      // Chrome icons come from the Claudette glyph set (`Icon` in components/ui).
      // Lucide's `icons` map stays only for the user-chosen repository icon.
      'no-restricted-imports': [
        'error',
        {
          paths: [
            {
              name: 'lucide-react',
              allowImportNames: ['icons'],
              message: 'Use <Icon name="..."> from components/ui; only `icons` (IconPicker, RepoIcon) may come from lucide-react.',
            },
          ],
        },
      ],
    },
  },
  {
    // The block kit is bundled for a sandboxed document frame with no Tauri,
    // no store and no i18n instance: everything it needs comes through its
    // BlockHost (components/blocks/host.tsx).
    files: ['src/components/blocks/**/*.{ts,tsx}'],
    ignores: ['src/components/blocks/**/*.test.{ts,tsx}'],
    rules: {
      'no-restricted-imports': [
        'error',
        {
          paths: [
            { name: 'lucide-react', message: 'Use <Icon name="..."> from components/ui/Icon.' },
            { name: 'react-i18next', message: 'Translate through useBlockHost().t.' },
            { name: '../ui', message: 'Import the leaf (../ui/Icon, ../ui/AgentStatusGlyph, ../ui/LoadingLabelView): the barrel pulls in i18n.' },
          ],
          patterns: [
            { group: ['**/services/tauri*', '@tauri-apps/*'], message: 'The block kit has no Tauri: use the BlockHost.' },
            { group: ['**/stores/*'], message: 'The block kit has no store: use the BlockHost.' },
            { group: ['**/i18n', '**/i18n/*'], message: 'The block kit has no i18n instance: use BlockHost.t.' },
            { group: ['**/StreamingContext', '**/components/chat/*', '../chat/*', '../shared/*'], message: 'The block kit stays free of chat code: use the BlockHost.' },
          ],
        },
      ],
    },
  },
])
