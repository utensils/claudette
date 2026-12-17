# Frontend (`src/ui/`)

React + TypeScript (strict) + Zustand + CSS modules, built with Vite and Bun, tested with vitest (not Jest).

## Checks

Run these from the repo root after any change here, test files included:

```bash
make typecheck lint-ui test-ui   # bunx tsc -b, lint:css + ESLint, vitest
make test-ui T=src/path/to/file.test.ts
```

vitest compiles with esbuild and does **not** type-check, so tests can pass while types are broken. CI runs `tsc` and `lint:css` but not ESLint.

## Rules

- **Types:** no `any`, `as any`, or `@ts-ignore`. `noUnusedLocals`, `noUnusedParameters` and `noFallthroughCasesInSwitch` are on.
- **State** that must survive navigation, workspace switching or event replay goes in the Zustand slices under `src/stores/slices/`, not in component-local state.
- **Tauri IPC** goes through the typed wrappers in `src/services/tauri/` (one module per domain; `services/tauri.ts` only re-exports them). Keep command names and payload shapes aligned with the Rust side, and don't add one-off `invoke` calls.
- **Colors:** every color is a `var(--token-name)` from `src/styles/theme.css`. Raw hex, `rgb()` or `rgba()` literals fail `bun run lint:css`. Allowed exceptions:
  - `rgba(var(--*-rgb), <alpha>)` for alpha layering
  - the `getPropertyValue(...) || "#..."` fallbacks in `theme.ts`
  - the CommandPalette `accentPreview` swatches
- **Strings:** user-visible strings use i18n keys from `src/locales/<lang>/`. Don't drop existing keys.
- **Layout:** macOS uses an overlay title bar (`titleBarStyle: "Overlay"`), which affects layout near the top of the window.
- **Preserve workflows:** each of these is a regression unless the task asks for it:
  - a removed button or context-menu action
  - changed keyboard behavior
  - lost selection
  - broken scrolling or terminal sizing
  - reordered tabs or sessions
  - a missing loading or error state
- **God files:** keep diffs in the frontend god files (root `AGENTS.md`) surgical. Extract a child component, hook or pure helper instead.

## UI primitives and the refresh rules

The design-system rules every new or touched screen follows. Tokens live in `src/styles/theme.css`; primitives live in `src/components/ui/` (import from `components/ui`).

- **Use the primitives.** Don't hand-roll these:
  - `AgentStatus`: the 3×3 pixel glyph for any agent or session state (`running`, `needs-you`, `plan`, `done`, `stopped`, `idle`, `waiting`, `sleeping`). Map app state with `agentStatusState()` in `utils/agentStatusState.ts`; `SessionStatusIcon` already wraps it. `waiting` is derived, never stored: pass `nextRunAt` from `nextRunAtByWorkspace` / `nextRunAtForWorkspace` in `utils/workspaceNextRun.ts`. Agent state is never a circle icon or a spinner.
  - `Icon`: every chrome glyph, `<Icon name="search" />` with a typed `IconName`. Sizes: 16 (default) in toolbars and menus, 14 in rows and the file tree, 12 only for CI check marks next to mono text. Colour is `currentColor`: `--text-muted` at rest, `--text-primary` on hover or selected; never coral (a primary button's icon takes the button's text colour). Decorative by default; pass `label` when the glyph is the only name for a control. Glyphs live in `components/ui/glyphs/glyphs.json`, drawn on the 16 grid (1.5px square-capped stroke, 0/45/90° only, octagons not circles, filled square nodes) and named for the job (`rail`, `thinking`), not the drawing. To add one, edit the JSON and run `bun run gen:glyphs`; `Icon.test.tsx` fails on a stale `glyphs.generated.ts` or a rule break.
  - `LoadingLabel`: loading that isn't an agent (fetching a diff, saving). A word (default `common:loading_label`), then after 1s the elapsed time in mono. No spinner.
  - `Mascot`: the five state poses (`idle`, `working`, `done`, `needs-you`, `offline`) at 32, 48, 64 or 96px, never smaller. Idle for empty states (including a modal that found nothing) and a quiet dashboard, working while an agent runs or while a whole modal or empty state is only a wait (scanning worktrees, detecting MCP servers, preparing a workspace environment; pair it with `LoadingLabel`, and use `ModalMascotState` in modals at 48px), done for work to review, needs-you on the needs-you panel, offline for a lost remote. Each SVG in `components/ui/mascot/` animates itself and honours reduced motion; they must stay identical to `assets/mascot/` (`Mascot.test.tsx` checks). The tray icon is separate.
  - Don't import from `lucide-react`, except its `icons` map in `IconPicker` / `RepoIcon` (a user's identity choice). Provider marks (Claude, Codex, Copilot, Antigravity) stay as given, monochrome beside text.
  - `Button` (`primary` / `secondary` / `ghost` / `destructive`, `sm` / `md`), `ToggleChip` (toolbar pill, `aria-pressed`), `Switch` (an on/off option at the right end of a row, `role="switch"`, neutral when on; not a checkbox), `FilterChip` (label + mono count; a toggle with `aria-pressed` on its own, a radio inside `FilterChipGroup`, which supplies `role="radiogroup"`, roving tabindex and arrow keys), `SegmentedControl` (`role="radiogroup"`, arrow keys), `Surface` (level 2 or 3), `StatTile`, and `MenuSurface` / `MenuSection` / `MenuItem` (`role="menu"`; pass `focusOnOpen` and `onClose`, or use `useMenuKeyboard` on your own `role="menu"` element, for focus-on-open, arrows, Escape and focus restore).
- **Accent budget.** Coral (`--accent-primary`) marks only a running agent, the one primary action on screen, and the one highlighted data mark (`--data-highlight`). Coral text uses `--accent-text`. Counts, costs, captions, sparklines and churn are never coral.
- **Elevation ladder.** 0 `--app-bg`; 1 `--sidebar-bg` + `--sidebar-border`; 2 `--surface-raised` + `--border-subtle` + `--edge-highlight` (cards, tiles); 3 `--surface-overlay` + `--border-subtle` + `--shadow-md` (menus) or `--shadow-lg` (modals). Never nest level 2 in level 2; use `--hover-bg` washes or dividers inside a card.
- **Type tokens.** Use the `--type-<style>-size` / `-lh` / `-weight` tokens (`micro`, `caption`, `body`, `body-strong`, `title`, `title-lg`, `metric`, `code`, `meta`, `wordmark`, `pixel-moment`) and no sizes in between; 11px is the floor. Numbers, costs, tokens, branches and paths are `--font-mono` with `font-variant-numeric: tabular-nums`. `--font-display` (Silkscreen) is for brand moments only.
- **Churn** uses `--diff-added-text` / `--diff-removed-text` and a real minus sign (−).
- **Sentence case** for every label, button and section header. No uppercase tracked labels.
- **Focus** on interactive primitives is a 2px `--focus-ring` outline at a 2px offset.
- **Motion.** Only the AgentStatus pulse loops, apart from the `Mascot` poses' own motion. Global keyframes `spin`, `fadeIn`, `fadeUp` and `pulse` live in `theme.css`; CSS modules hash bare animation names, so reference them as `animation: global(fadeUp) …`. Respect `prefers-reduced-motion`.
- **New theme tokens** go in the first `:root` block, in `THEMEABLE_VARS` (`utils/theme.ts`) when they are colours, and must derive per theme, including user JSON / Base16 themes (`data-user-theme`; see the derived rule after `:root`). `utils/themeTokenParity.test.ts` and `utils/themeContrast.test.ts` (contrast floors per built-in theme) enforce this.
- **Fonts are bundled** (`@font-face` at the top of `theme.css`). Don't add font CDN links.

## Tests

- Use `describe` / `it` / `expect`.
- Reset Zustand state with `useAppStore.setState()` in `beforeEach`.
- No test database: frontend tests cover pure state and logic. Move behavior-heavy UI logic into pure helpers and test those.
- Build fixtures from the real type definitions (for example `TerminalTab` in `types/terminal.ts`); never guess field names. Reuse the `make*` helpers in nearby test files.
