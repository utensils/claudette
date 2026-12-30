import {
  useState,
  useMemo,
  useEffect,
  useRef,
  useCallback,
  useDeferredValue,
  type ReactNode,
} from "react";
import { openClaudetteTerminal, toggleTerminalView } from "../terminal/terminalTabActions";
import { revealSetupTerminal } from "../terminal/terminalTabActions";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { applyTheme, applyUserFonts, findTheme, loadAllThemes, cacheThemePreference, getThemeDataAttr } from "../../utils/theme";
import {
  adjustTerminalFontSize,
  adjustUiFontSize,
  resetTerminalFontSize,
  resetUiFontSize,
} from "../../utils/fontSettings";
import {
  setAppSetting,
  stopAgent,
  resetAgentSession,
  generateWorkspaceName,
  createWorkspace as createWorkspaceService,
  getRepoConfig,
  runWorkspaceSetup,
} from "../../services/tauri";
import { applySelectedModel } from "../chat/applySelectedModel";
import { useModelRegistry } from "../chat/useModelRegistry";
import { runAndRecordSetupScript } from "../../utils/setupScriptMessage";
import {
  getCachedWorkspaceFiles,
  getStaleWorkspaceFiles,
  loadWorkspaceFilesCached,
} from "../../utils/workspaceFileCache";
import type { ThemeDefinition } from "../../types/theme";
import { scoreCommand } from "./searchScore";
import {
  buildCommands,
  buildThemeCommands,
  buildModelCommands,
  buildEffortCommands,
  groupCommandsByCategory,
  type FileEntry,
  type GroupedCommands,
} from "./commands";
import {
  DEFAULT_FILE_SEARCH_LIMIT,
  prepareFileSearchIndex,
  searchFileIndex,
  type FileSearchResult,
} from "./fileFuzzySearch";
import { makeChatMessage } from "../../utils/chatMessage";
import styles from "./CommandPalette.module.css";
import { Icon } from "../ui";
import { isCodeUntrusted } from "../../utils/codeTrust";

const FILE_RESULT_ROW_HEIGHT = 52;
const FILE_RESULT_OVERSCAN = 6;

function renderHighlightedText(text: string, matches: readonly number[]) {
  if (matches.length === 0) return text;
  const matchSet = new Set(matches);
  const chunks: ReactNode[] = [];
  let plainStart = 0;
  for (let index = 0; index < text.length; index += 1) {
    if (!matchSet.has(index)) continue;
    if (plainStart < index) {
      chunks.push(text.slice(plainStart, index));
    }
    chunks.push(
      <mark key={`${index}-${text[index]}`} className={styles.matchHighlight}>
        {text[index]}
      </mark>,
    );
    plainStart = index + 1;
  }
  if (plainStart < text.length) {
    chunks.push(text.slice(plainStart));
  }
  return chunks;
}

function dirnameMatches(result: FileSearchResult): number[] {
  const dirnameLength = result.entry.dirname.length;
  if (dirnameLength === 0) return [];
  return result.pathMatches.filter((index) => index < dirnameLength);
}

export function CommandPalette() {
  const { t } = useTranslation(["chat", "common"]);
  const toggleCommandPalette = useAppStore((s) => s.toggleCommandPalette);
  const toggleSidebar = useAppStore((s) => s.toggleSidebar);
  const toggleRightSidebar = useAppStore((s) => s.toggleRightSidebar);
  const toggleFuzzyFinder = useAppStore((s) => s.toggleFuzzyFinder);
  const openModal = useAppStore((s) => s.openModal);
  const selectedWorkspaceId = useAppStore((s) => s.selectedWorkspaceId);
  const claudetteTerminalEnabled = useAppStore((s) => s.claudetteTerminalEnabled);
  const selectedWorkspaceFilesRefreshNonce = useAppStore((s) =>
    s.selectedWorkspaceId
      ? (s.fileTreeRefreshNonceByWorkspace[s.selectedWorkspaceId] ?? 0)
      : 0,
  );
  // Active chat session within the selected workspace. Agent-scoped
  // commands (stop, reset, model-change teardown) run against a session
  // id, not the workspace id.
  const selectedSessionId = useAppStore((s) =>
    s.selectedWorkspaceId
      ? s.selectedSessionIdByWorkspaceId[s.selectedWorkspaceId] ?? null
      : null,
  );
  const workspaces = useAppStore((s) => s.workspaces);
  const addWorkspace = useAppStore((s) => s.addWorkspace);
  const selectWorkspace = useAppStore((s) => s.selectWorkspace);
  const addChatMessage = useAppStore((s) => s.addChatMessage);
  const addToast = useAppStore((s) => s.addToast);
  const updateWorkspace = useAppStore((s) => s.updateWorkspace);
  const currentThemeId = useAppStore((s) => s.currentThemeId);
  const setCurrentThemeId = useAppStore((s) => s.setCurrentThemeId);
  const themeMode = useAppStore((s) => s.themeMode);
  const setThemeDark = useAppStore((s) => s.setThemeDark);
  const setThemeLight = useAppStore((s) => s.setThemeLight);

  // Resolve current repo from selected workspace
  const currentRepoId = useMemo(() => {
    if (!selectedWorkspaceId) return null;
    const ws = workspaces.find((w) => w.id === selectedWorkspaceId);
    return ws?.repository_id ?? null;
  }, [selectedWorkspaceId, workspaces]);

  const thinkingEnabled = useAppStore(
    (s) => (selectedSessionId ? s.thinkingEnabled[selectedSessionId] ?? false : false),
  );
  const planMode = useAppStore(
    (s) => (selectedSessionId ? s.planMode[selectedSessionId] ?? false : false),
  );
  const fastMode = useAppStore(
    (s) => (selectedSessionId ? s.fastMode[selectedSessionId] ?? false : false),
  );
  const effortLevel = useAppStore(
    (s) => (selectedSessionId ? s.effortLevel[selectedSessionId] ?? "auto" : "auto"),
  );
  const selectedModel = useAppStore(
    (s) => (selectedSessionId ? s.selectedModel[selectedSessionId] ?? "opus" : "opus"),
  );
  const selectedModelProvider = useAppStore(
    (s) => (selectedSessionId ? s.selectedModelProvider[selectedSessionId] ?? "anthropic" : "anthropic"),
  );
  const setThinkingEnabled = useAppStore((s) => s.setThinkingEnabled);
  const setPlanMode = useAppStore((s) => s.setPlanMode);
  const setFastMode = useAppStore((s) => s.setFastMode);
  const setEffortLevel = useAppStore((s) => s.setEffortLevel);
  const clearAgentQuestion = useAppStore((s) => s.clearAgentQuestion);
  const clearPlanApproval = useAppStore((s) => s.clearPlanApproval);
  const clearAgentApproval = useAppStore((s) => s.clearAgentApproval);
  const openFileTab = useAppStore((s) => s.openFileTab);
  const keybindings = useAppStore((s) => s.keybindings);
  const commandPaletteInitialMode = useAppStore((s) => s.commandPaletteInitialMode);
  const clearCommandPaletteInitialMode = useAppStore((s) => s.clearCommandPaletteInitialMode);

  const [query, setQuery] = useState("");
  const [selectedIndex, setSelectedIndex] = useState(0);
  const [themes, setThemes] = useState<ThemeDefinition[]>([]);
  const [mode, setMode] = useState<"main" | "theme" | "model" | "effort" | "file">("main");
  // Snapshot the mode the palette was opened in (main via Cmd+Shift+P,
  // file via Cmd+P). Escape closes when we're back at the entry mode;
  // otherwise it pops up one level to main. Read once via getState() so
  // we capture the initial mode synchronously at mount, before the
  // effect below clears `commandPaletteInitialMode`.
  const [entryMode] = useState<"main" | "file">(() =>
    useAppStore.getState().commandPaletteInitialMode === "file" ? "file" : "main",
  );
  const [fileEntries, setFileEntries] = useState<FileEntry[]>([]);
  const [filesLoading, setFilesLoading] = useState(false);
  const [filesLoadError, setFilesLoadError] = useState<string | null>(null);
  const [resultsScrollTop, setResultsScrollTop] = useState(0);
  const [resultsViewportHeight, setResultsViewportHeight] = useState(0);
  // Monotonic token bumped on each `enterFileMode` invocation so a late
  // `listWorkspaceFiles` response from a previous workspace can detect it's
  // stale and skip overwriting `fileEntries` with the wrong list.
  const filesLoadVersionRef = useRef(0);
  const originalThemeIdRef = useRef(currentThemeId);
  const resultsRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    loadAllThemes().then(setThemes).catch(console.error);
  }, []);

  // `autoFocus` is best-effort: in the Tauri webview the palette can mount
  // while the OS still has focus elsewhere, so the search input never picks
  // it up and Arrow keys fall through to the document. Schedule an explicit
  // focus on mount and after each sub-mode transition so the keyboard
  // handler on the input is the one that fires.
  useEffect(() => {
    const id = requestAnimationFrame(() => inputRef.current?.focus());
    return () => cancelAnimationFrame(id);
  }, [mode]);

  useEffect(() => {
    const el = resultsRef.current;
    if (!el) return;
    const updateHeight = () => setResultsViewportHeight(el.clientHeight);
    updateHeight();
    if (typeof ResizeObserver === "undefined") {
      window.addEventListener("resize", updateHeight);
      return () => window.removeEventListener("resize", updateHeight);
    }
    const resizeObserver = new ResizeObserver(updateHeight);
    resizeObserver.observe(el);
    return () => resizeObserver.disconnect();
  }, []);

  useEffect(() => {
    const el = resultsRef.current;
    if (el) el.scrollTop = 0;
    setResultsScrollTop(0);
  }, [mode, query]);

  const close = toggleCommandPalette;

  /** Apply a theme and re-apply user font/zoom overrides on top. */
  const applyThemeWithFonts = useCallback((id: string) => {
    applyTheme(findTheme(themes, id));
    const s = useAppStore.getState();
    applyUserFonts(s.fontFamilySans, s.fontFamilyMono, s.uiFontSize);
  }, [themes]);

  const applyThemeById = useCallback((id: string) => {
    const theme = findTheme(themes, id);
    applyThemeWithFonts(theme.id);
    setCurrentThemeId(theme.id);
    // Write to the mode-appropriate key so the Settings UI stays consistent.
    // In system mode, apply to the key for the currently active OS preference.
    const isSystemDark = window.matchMedia("(prefers-color-scheme: dark)").matches;
    const effectiveMode = themeMode === "system" ? (isSystemDark ? "dark" : "light") : themeMode;
    if (effectiveMode === "light") {
      setThemeLight(theme.id);
      const state = useAppStore.getState();
      const darkTheme = findTheme(themes, state.themeDark);
      cacheThemePreference(themeMode, getThemeDataAttr(darkTheme), getThemeDataAttr(theme));
      setAppSetting("theme_light", theme.id).catch(console.error);
    } else {
      setThemeDark(theme.id);
      const state = useAppStore.getState();
      const lightTheme = findTheme(themes, state.themeLight);
      cacheThemePreference(themeMode, getThemeDataAttr(theme), getThemeDataAttr(lightTheme));
      setAppSetting("theme_dark", theme.id).catch(console.error);
    }
  }, [applyThemeWithFonts, setCurrentThemeId, themeMode, themes, setThemeDark, setThemeLight]);

  const handleCreateWorkspace = useCallback(async (repoId: string) => {
    try {
      const generated = await generateWorkspaceName();
      const result = await createWorkspaceService(repoId, generated.slug, true);
      // Stamp the UI-only `remote_connection_id` as local. Don't rely on
      // the backend's early `workspaces-changed` emit having stamped the
      // row first; an `undefined` value strands environment preparation.
      addWorkspace({ ...result.workspace, remote_connection_id: null });
      selectWorkspace(result.workspace.id);
      const sessionId = result.default_session_id;
      if (generated.message) {
        addChatMessage(
          sessionId,
          makeChatMessage({
            workspaceId: result.workspace.id,
            sessionId,
            role: "System",
            content: generated.message,
          }),
        );
      }
      // Check for setup script and prompt for confirmation.
      try {
        const config = await getRepoConfig(repoId);
        const repo = useAppStore.getState().repositories.find((r) => r.id === repoId);
        const script = config.setup_script ?? repo?.setup_script;
        const source = config.setup_script ? "repo" : "settings";
        if (script && !isCodeUntrusted(result.workspace)) {
          if (repo?.setup_script_auto_run) {
            const wsId = result.workspace.id;
            runAndRecordSetupScript({
              sessionId,
              workspaceId: wsId,
              source,
              run: () => runWorkspaceSetup(wsId),
              deps: {
                addChatMessage,
                setRunningSetupScript: useAppStore.getState().setRunningSetupScript,
                addToast,
                revealSetupTerminal: (ws, session) => void revealSetupTerminal(ws, session),
                workspaceName: result.workspace.name,
              },
            });
          } else {
            openModal("confirmSetupScript", {
              workspaceId: result.workspace.id,
              sessionId,
              repoId,
              script,
              source,
            });
          }
        }
      } catch {
        // No config — no setup script to run.
      }
    } catch (e) {
      console.error("Failed to create workspace:", e);
    }
  }, [addWorkspace, selectWorkspace, addChatMessage, addToast, openModal]);

  const enterThemeMode = useCallback(() => {
    setMode("theme");
    setQuery("");
    setSelectedIndex(0);
  }, []);

  const enterModelMode = useCallback(() => {
    setMode("model");
    setQuery("");
    setSelectedIndex(0);
  }, []);

  const enterEffortMode = useCallback(() => {
    setMode("effort");
    setQuery("");
    setSelectedIndex(0);
  }, []);

  const enterFileMode = useCallback(() => {
    if (!selectedWorkspaceId) return;
    setMode("file");
    setQuery("");
    setSelectedIndex(0);
    setFilesLoadError(null);
    const cached = getCachedWorkspaceFiles(
      selectedWorkspaceId,
      selectedWorkspaceFilesRefreshNonce,
    );
    const stale = cached ?? getStaleWorkspaceFiles(selectedWorkspaceId);
    if (stale) {
      setFileEntries(stale);
      setFilesLoading(false);
    } else {
      setFileEntries([]);
      setFilesLoading(true);
    }
    const version = ++filesLoadVersionRef.current;
    loadWorkspaceFilesCached(
      selectedWorkspaceId,
      selectedWorkspaceFilesRefreshNonce,
    )
      .then((entries) => {
        if (version !== filesLoadVersionRef.current) return;
        setFileEntries(entries);
        setFilesLoading(false);
      })
      .catch((err) => {
        if (version !== filesLoadVersionRef.current) return;
        console.error("[CommandPalette] Failed to load workspace files:", err);
        if (!stale) setFileEntries([]);
        setFilesLoadError(String(err));
        setFilesLoading(false);
      });
  }, [selectedWorkspaceId, selectedWorkspaceFilesRefreshNonce]);

  // If the palette was opened with an initial file mode (e.g. via Cmd+O), enter it.
  useEffect(() => {
    if (commandPaletteInitialMode === "file") {
      clearCommandPaletteInitialMode();
      enterFileMode();
    }
  }, [commandPaletteInitialMode, clearCommandPaletteInitialMode, enterFileMode]);

  const exitSubMenu = useCallback(() => {
    setMode("main");
    setQuery("");
    setSelectedIndex(0);
    // Revert any theme preview
    if (themes.length > 0) {
      applyThemeWithFonts(originalThemeIdRef.current);
    }
  }, [themes]);

  // Build main commands
  const mainCommands = useMemo(
    () =>
      buildCommands({
        toggleSidebar,
        toggleTerminalPanel: () => void toggleTerminalView(),
        showClaudetteTerminal:
          claudetteTerminalEnabled && selectedWorkspaceId
            ? () => void openClaudetteTerminal(selectedWorkspaceId)
            : undefined,
        toggleRightSidebar,
        toggleFuzzyFinder,
        openClaudetteChat: useAppStore.getState().openClaudetteChat,
        toggleClaudetteChatDrawer: useAppStore.getState().toggleClaudetteChatDrawer,
        openModal,
        openSettings: useAppStore.getState().openSettings,
        openWorkflows: useAppStore.getState().openWorkflows,
        zoomIn: () => adjustUiFontSize(+1),
        zoomOut: () => adjustUiFontSize(-1),
        resetZoom: () => resetUiFontSize(),
        terminalZoomIn: () => adjustTerminalFontSize(+1),
        terminalZoomOut: () => adjustTerminalFontSize(-1),
        resetTerminalZoom: () => resetTerminalFontSize(),
        close,
        keybindings,
        themes,
        applyThemeById,
        enterThemeMode,
        enterModelMode,
        enterEffortMode,
        enterFileMode,
        selectedWorkspaceId,
        selectedSessionId,
        currentRepoId,
        createWorkspace: handleCreateWorkspace,
        thinkingEnabled,
        setThinkingEnabled,
        planMode,
        setPlanMode,
        fastMode,
        setFastMode,
        effortLevel,
        setEffortLevel,
        selectedModel,
        selectedModelProvider,
        persistSetting: (key: string, value: string) => setAppSetting(key, value).catch(console.error),
        stopAgent: (sessionId: string) => {
          const state = useAppStore.getState();
          const queue = state.queuedMessages[sessionId];
          if (queue && queue.length > 0) {
            state.setQueuedMessageAutoDispatchPaused(sessionId, true);
          }
          return stopAgent(sessionId);
        },
        resetAgentSession: (sessionId: string) => resetAgentSession(sessionId),
        clearAgentQuestion: (sessionId: string) => clearAgentQuestion(sessionId),
        clearPlanApproval: (sessionId: string) => clearPlanApproval(sessionId),
        clearAgentApproval: (sessionId: string) => clearAgentApproval(sessionId),
        updateWorkspace: (id: string, updates: Record<string, unknown>) => updateWorkspace(id, updates),
      }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [themes, selectedWorkspaceId, claudetteTerminalEnabled, selectedSessionId, currentRepoId, thinkingEnabled, planMode, fastMode, effortLevel, selectedModel, selectedModelProvider, keybindings, enterThemeMode, enterFileMode, applyThemeById, handleCreateWorkspace, clearAgentApproval, t],
  );

  // Build sub-menu command lists
  const themeCommands = useMemo(
    () => buildThemeCommands(themes, applyThemeById, close),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [themes, applyThemeById, t],
  );

  // Single source for visibility — `useModelRegistry` applies the
  // Claude-OAuth Pi-anthropic gate so the palette can't surface a
  // model the Rust resolver would refuse.
  const modelRegistry = useModelRegistry();

  const modelCommands = useMemo(
    () => buildModelCommands(
      selectedModel,
      async (model: string, providerId = "anthropic") => {
        if (!selectedSessionId || (model === selectedModel && providerId === selectedModelProvider)) return;
        await applySelectedModel(selectedSessionId, model, providerId);
      },
      close,
      modelRegistry,
      selectedModelProvider,
    ),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [selectedModel, selectedModelProvider, selectedSessionId, modelRegistry, t],
  );

  const effortCommands = useMemo(
    () => buildEffortCommands(
      selectedModel,
      effortLevel,
      async (level: string) => {
        if (!selectedSessionId) return;
        useAppStore.getState().setEffortLevel(selectedSessionId, level);
        await setAppSetting(`effort_level:${selectedSessionId}`, level);
      },
      close,
      selectedModelProvider,
      {
        codexReasoningEffort: t("codex_reasoning_effort"),
        codexSetReasoningEffort: t("codex_set_reasoning_effort"),
      },
    ),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [selectedModel, selectedModelProvider, effortLevel, selectedSessionId, t],
  );

  const fileSearchIndex = useMemo(
    () => prepareFileSearchIndex(fileEntries),
    [fileEntries],
  );
  const deferredFileQuery = useDeferredValue(mode === "file" ? query : "");
  const fileResults = useMemo(
    () =>
      mode === "file"
        ? searchFileIndex(fileSearchIndex, deferredFileQuery, DEFAULT_FILE_SEARCH_LIMIT)
        : [],
    [deferredFileQuery, fileSearchIndex, mode],
  );
  const fileSearchSettled = mode !== "file" || deferredFileQuery === query;

  // Active command list based on mode
  const activeCommands =
    mode === "theme" ? themeCommands
    : mode === "model" ? modelCommands
    : mode === "effort" ? effortCommands
    : mainCommands;

  const filteredCommands = useMemo(() => {
    if (mode === "file") return [];
    if (!query.trim()) return activeCommands;

    const scored = activeCommands
      .map((cmd) => ({
        cmd,
        score: scoreCommand(cmd.name, cmd.description, cmd.keywords, query),
      }))
      .filter(({ score }) => score > 0)
      .sort((a, b) => b.score - a.score);

    return scored.map(({ cmd }) => cmd);
  }, [activeCommands, mode, query]);

  const grouped = useMemo<GroupedCommands[]>(() => {
    if (mode === "theme") {
      return filteredCommands.length > 0
        ? [{ category: "theme", label: t("common:palette_select_theme"), commands: filteredCommands }]
        : [];
    }
    if (mode === "file") {
      return [];
    }
    // When searching, show a flat ranked list (no category grouping)
    // so the relevance sort isn't overridden by category order.
    if (query.trim()) {
      return filteredCommands.length > 0
        ? [{ category: "general", label: t("common:palette_results"), commands: filteredCommands }]
        : [];
    }
    return groupCommandsByCategory(filteredCommands);
  }, [filteredCommands, mode, t]);

  // Rendered (visual) order — what arrow keys must index into so the
  // highlighted row and the command executed on Enter always agree.
  // Without this, browsing the main mode (no query) would highlight the
  // category-sorted row N but Enter would fire activeCommands[N].
  const flatCommands = useMemo(
    () => grouped.flatMap((g) => g.commands),
    [grouped],
  );
  const resultCount = mode === "file" ? fileResults.length : flatCommands.length;

  // Keep the highlight within bounds when filtering shrinks the list
  // (e.g. typing extra characters that remove matches under the cursor).
  useEffect(() => {
    if (resultCount === 0) {
      if (selectedIndex !== 0) setSelectedIndex(0);
      return;
    }
    if (selectedIndex > resultCount - 1) {
      setSelectedIndex(resultCount - 1);
    }
  }, [resultCount, selectedIndex]);

  // Theme live preview on arrow navigation (only in theme mode)
  useEffect(() => {
    if (mode !== "theme" || themes.length === 0) return;
    const cmd = flatCommands[selectedIndex];
    if (cmd?.id.startsWith("theme:")) {
      const themeId = cmd.id.slice("theme:".length);
      applyThemeWithFonts(themeId);
    }
  }, [selectedIndex, flatCommands, themes, mode]);

  // Revert theme on unmount (safety net)
  useEffect(() => {
    return () => {
      const storeThemeId = useAppStore.getState().currentThemeId;
      loadAllThemes()
        .then((all) => {
          applyTheme(findTheme(all, storeThemeId));
          const s = useAppStore.getState();
          applyUserFonts(s.fontFamilySans, s.fontFamilyMono, s.uiFontSize);
        })
        .catch(() => {});
    };
  }, []);

  // Scroll selected item into view
  useEffect(() => {
    if (mode === "file") {
      const el = resultsRef.current;
      if (!el) return;
      const top = selectedIndex * FILE_RESULT_ROW_HEIGHT;
      const bottom = top + FILE_RESULT_ROW_HEIGHT;
      if (top < el.scrollTop) {
        el.scrollTop = top;
      } else if (bottom > el.scrollTop + el.clientHeight) {
        el.scrollTop = bottom - el.clientHeight;
      }
      return;
    }
    const el = resultsRef.current?.querySelector(`[data-index="${selectedIndex}"]`);
    el?.scrollIntoView({ block: "nearest" });
  }, [mode, selectedIndex]);

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setSelectedIndex((i) =>
        resultCount === 0 ? 0 : Math.min(i + 1, resultCount - 1),
      );
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setSelectedIndex((i) => Math.max(i - 1, 0));
    } else if (e.key === "Enter" && mode === "file") {
      e.preventDefault();
      const currentResults = fileSearchSettled
        ? fileResults
        : searchFileIndex(fileSearchIndex, query, DEFAULT_FILE_SEARCH_LIMIT);
      const selectedResult = currentResults[selectedIndex] ?? currentResults[0];
      if (!selectedResult) return;
      if (selectedWorkspaceId) {
        openFileTab(selectedWorkspaceId, selectedResult.entry.path);
      }
      close();
    } else if (e.key === "Enter" && flatCommands[selectedIndex]) {
      e.preventDefault();
      flatCommands[selectedIndex].execute();
    } else if (e.key === "Escape") {
      e.preventDefault();
      // Stop propagation so the global keyboard shortcut handler doesn't
      // also close the palette when we just want to exit theme mode.
      e.nativeEvent.stopImmediatePropagation();
      // Close when we're at the mode the palette opened in. Otherwise
      // pop one level back to main. This makes Cmd+P → Esc dismiss the
      // palette instead of revealing the Cmd+Shift+P main menu.
      if (mode === entryMode) {
        if (themes.length > 0) {
          applyThemeWithFonts(originalThemeIdRef.current);
        }
        close();
      } else {
        exitSubMenu();
      }
    } else if (e.key === "Backspace" && query === "" && mode !== "main") {
      // Backspace on empty input in sub-menu → go back
      exitSubMenu();
    }
  };

  const handleBackdropClick = () => {
    if (themes.length > 0) {
      applyThemeWithFonts(originalThemeIdRef.current);
    }
    close();
  };

  // Fallback keydown for the whole card: result rows preventDefault on
  // mousedown so the input keeps focus, but any other focus drift (browser
  // weirdness, an injected button taking focus) would leave arrow keys
  // dead. Re-dispatch them through the same handler, and for any printable
  // key bounce focus back to the input AND apply the character so the
  // triggering keystroke isn't dropped.
  const handleCardKeyDown = (e: React.KeyboardEvent) => {
    if (e.target === inputRef.current) return;
    if (
      e.key === "ArrowDown" ||
      e.key === "ArrowUp" ||
      e.key === "Enter" ||
      e.key === "Escape" ||
      e.key === "Backspace"
    ) {
      handleKeyDown(e);
      return;
    }
    if (e.key.length === 1 && !e.metaKey && !e.ctrlKey && !e.altKey) {
      e.preventDefault();
      inputRef.current?.focus();
      setQuery((q) => q + e.key);
      setSelectedIndex(0);
    }
  };

  const visibleFileRange = useMemo(() => {
    if (mode !== "file") return { start: 0, end: 0 };
    const viewport = resultsViewportHeight || 360;
    const start = Math.max(
      0,
      Math.floor(resultsScrollTop / FILE_RESULT_ROW_HEIGHT) - FILE_RESULT_OVERSCAN,
    );
    const visibleCount = Math.ceil(viewport / FILE_RESULT_ROW_HEIGHT) + FILE_RESULT_OVERSCAN * 2;
    return {
      start,
      end: Math.min(fileResults.length, start + visibleCount),
    };
  }, [fileResults.length, mode, resultsScrollTop, resultsViewportHeight]);
  const visibleFileResults = useMemo(
    () => fileResults.slice(visibleFileRange.start, visibleFileRange.end),
    [fileResults, visibleFileRange.end, visibleFileRange.start],
  );
  const fileResultsHeight = fileResults.length * FILE_RESULT_ROW_HEIGHT;

  let flatIndex = 0;

  return (
    <div className={styles.backdrop} onClick={handleBackdropClick}>
      <div
        className={styles.card}
        onClick={(e) => e.stopPropagation()}
        onKeyDown={handleCardKeyDown}
      >
        <div className={styles.inputRow}>
          {mode !== "main" ? (
            <button
              className={styles.backBtn}
              onClick={exitSubMenu}
              title={t("common:palette_back")}
              type="button"
            >
              <Icon name="chevron-left" />
            </button>
          ) : (
            <Icon name="search" className={styles.inputIcon} />
          )}
          <input
            ref={inputRef}
            className={styles.input}
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setSelectedIndex(0);
            }}
            onKeyDown={handleKeyDown}
            placeholder={
              mode === "theme" ? t("common:palette_placeholder_theme")
              : mode === "model" ? t("common:palette_placeholder_model")
              : mode === "effort" ? t("common:palette_placeholder_effort")
              : mode === "file" ? t("common:palette_placeholder_file")
              : t("common:palette_placeholder_main")
            }
            autoFocus
            autoComplete="off"
            autoCorrect="off"
            autoCapitalize="off"
            spellCheck={false}
          />
          {mode !== "main" && (
            <span className={styles.modeBadge}>
              {mode === "theme" ? t("common:palette_badge_theme")
                : mode === "model" ? t("common:palette_badge_model")
                : mode === "effort" ? t("common:palette_badge_effort")
                : t("common:palette_badge_files")}
            </span>
          )}
        </div>

        <div
          className={styles.results}
          ref={resultsRef}
          onScroll={(e) => {
            if (mode === "file") {
              setResultsScrollTop(e.currentTarget.scrollTop);
            }
          }}
        >
          {resultCount === 0 ? (
            <div className={styles.empty}>
              {mode === "theme" ? t("common:palette_empty_themes")
                : mode === "model" ? t("common:palette_empty_models")
                : mode === "effort" ? t("common:palette_empty_levels")
                : mode === "file" ? (filesLoading ? t("common:palette_loading_files") : filesLoadError ? t("common:palette_files_load_failed", { error: filesLoadError }) : t("common:palette_empty_files"))
                : t("common:palette_empty_commands")}
            </div>
          ) : mode === "file" ? (
            <div
              className={styles.virtualFileList}
              style={{ height: fileResultsHeight }}
            >
              {visibleFileResults.map((result, offset) => {
                const idx = visibleFileRange.start + offset;
                const dirname = result.entry.dirname;
                return (
                  <div
                    key={result.entry.path}
                    data-index={idx}
                    className={`${styles.result} ${styles.fileResult} ${idx === selectedIndex ? styles.resultSelected : ""}`}
                    style={{
                      height: FILE_RESULT_ROW_HEIGHT,
                      transform: `translateY(${idx * FILE_RESULT_ROW_HEIGHT}px)`,
                    }}
                    onClick={() => {
                      if (!fileSearchSettled) return;
                      if (selectedWorkspaceId) {
                        openFileTab(selectedWorkspaceId, result.entry.path);
                      }
                      close();
                    }}
                    onMouseDown={(e) => e.preventDefault()}
                    onMouseEnter={() => setSelectedIndex(idx)}
                  >
                    <Icon name="file" className={styles.resultIcon} />
                    <div className={styles.resultBody}>
                      <div className={styles.resultName}>
                        {renderHighlightedText(result.entry.basename, result.basenameMatches)}
                      </div>
                      {dirname && (
                        <div className={styles.resultDescription}>
                          {renderHighlightedText(dirname, dirnameMatches(result))}
                        </div>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          ) : (
            grouped.map((group) => {
              const items = group.commands.map((cmd) => {
                const idx = flatIndex++;
                const isTheme = cmd.id.startsWith("theme:");
                const themeColor = isTheme
                  ? themes.find((t) => t.id === cmd.id.slice("theme:".length))
                      ?.colors["accent-primary"]
                  : undefined;
                const isActive = isTheme &&
                  cmd.id.slice("theme:".length) === currentThemeId;

                return (
                  <div
                    key={cmd.id}
                    data-index={idx}
                    className={`${styles.result} ${idx === selectedIndex ? styles.resultSelected : ""}`}
                    onClick={() => cmd.execute()}
                    onMouseDown={(e) => e.preventDefault()}
                    onMouseEnter={() => setSelectedIndex(idx)}
                  >
                    {themeColor ? (
                      <span
                        className={styles.themeSwatch}
                        style={{ background: themeColor }}
                      />
                    ) : (
                      <Icon name={cmd.icon} className={styles.resultIcon} />
                    )}
                    <div className={styles.resultBody}>
                      <div className={styles.resultName}>
                        {cmd.name}
                        {isActive && (
                          <span className={styles.activeBadge}>{t("common:palette_current")}</span>
                        )}
                      </div>
                      {cmd.description && (
                        <div className={styles.resultDescription}>
                          {cmd.description}
                        </div>
                      )}
                    </div>
                    {cmd.shortcut && (
                      <div className={styles.shortcut}>
                        {cmd.shortcut.split("+").map((key) => (
                          <span key={key} className={styles.kbd}>
                            {key}
                          </span>
                        ))}
                      </div>
                    )}
                  </div>
                );
              });

              return (
                <div key={group.category}>
                  {mode === "main" && (
                    <div className={styles.categoryHeader}>{group.label}</div>
                  )}
                  {items}
                </div>
              );
            })
          )}
        </div>

        <div className={styles.footer}>
          <span className={styles.footerHint}>
            <span className={styles.kbd}>↑↓</span> {t("common:palette_hint_navigate")}
          </span>
          <span className={styles.footerHint}>
            <span className={styles.kbd}>↵</span> {t("common:palette_hint_select")}
          </span>
          <span className={styles.footerHint}>
            <span className={styles.kbd}>esc</span>
            {mode !== "main" ? ` ${t("common:palette_hint_back")}` : ` ${t("common:palette_hint_close")}`}
          </span>
        </div>
      </div>
    </div>
  );
}
