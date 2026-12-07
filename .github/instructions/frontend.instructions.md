---
applyTo: "src/ui/**/*.ts,src/ui/**/*.tsx,src/ui/**/*.css"
---

Frontend code is React, TypeScript strict mode, Zustand, CSS modules, Vite, Bun, and Vitest. Do not use `any`; read the actual type definitions before constructing fixtures or Tauri payloads.

State belongs in the existing Zustand slices under `src/ui/src/stores/slices/`. Add or update a domain slice instead of growing component-local state that must survive navigation, workspace switching, or event replay.

Keep large components from becoming god files. Before adding substantial logic to `Sidebar.tsx`, `ChatPanel.tsx`, `ChatInputArea.tsx`, `TerminalPanel.tsx`, `hooks/useAgentStream.ts`, settings sections, or large CSS modules (`Settings.module.css`, `ChatPanel.module.css`), prefer a focused child component, hook, pure helper, or testable logic module in the same feature folder.

Preserve established workflows and UI affordances. Treat removed buttons, changed keyboard behavior, lost selection, broken scrolling, altered terminal sizing, dropped context-menu actions, changed tab/session ordering, and missing loading/error states as regressions unless explicitly requested.

Use existing service wrappers in `src/ui/src/services/tauri/` (one module per domain; `services/tauri.ts` only re-exports them) for Tauri IPC. Keep command names and payload shapes aligned with Rust models and commands. Do not bypass typed wrappers for one-off `invoke` calls when a service module owns the domain.

All colors outside `src/ui/src/styles/theme.css` must use CSS custom properties, usually `var(--token-name)` or `rgba(var(--token-rgb), alpha)`. Do not add raw hex/rgb/rgba literals to components or CSS modules.

Follow the UI refresh rules in `src/ui/AGENTS.md` ("UI primitives and the refresh rules"). Use the primitives in `src/ui/src/components/ui/` instead of hand-rolled buttons, chips, segmented controls, stat tiles, surfaces or menus, and `AgentStatus` (with `utils/agentStatusState.ts`) for any agent state rather than spinners or circle icons. Chrome icons use `Icon` (`components/ui`, glyphs in `components/ui/glyphs/glyphs.json`, regenerate with `bun run gen:glyphs`) at 16px in toolbars and menus, 14px in rows and the file tree, 12px only for CI marks; never coral. Don't import from `lucide-react` except `icons` in `IconPicker` and `RepoIcon`. Non-agent loading uses `LoadingLabel`, not a spinner. The mascot is the `Mascot` primitive (poses `idle`, `working`, `done`, `needs-you`, `offline`; 32px minimum; `working` with `LoadingLabel` when a whole modal or empty state is only a wait, `idle` when it found nothing), with its SVGs kept identical to `assets/mascot/`. Coral `--accent-primary` is only for a running agent, the single primary action and one highlighted data mark; coral text uses `--accent-text`. Use the elevation ladder (`--surface-raised` / `--surface-overlay` with `--border-subtle`), the `--type-*` scale (11px floor), mono tabular figures for numbers, `--diff-added-text` / `--diff-removed-text` for churn, and sentence-case labels.

Prefer logic tests for behavior-heavy UI. Put pure behavior in helpers when possible and cover it with Vitest. For TypeScript changes, run `make typecheck` (`bunx tsc -b`); test passing alone is not enough.

Do not update `bun.lock` unless dependency changes are intentional. Use Bun commands, not npm or yarn.
