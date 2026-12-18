import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useTranslation } from "react-i18next";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { listen } from "@tauri-apps/api/event";
import {
  writeText as clipboardWriteText,
  readText as clipboardReadText,
} from "@tauri-apps/plugin-clipboard-manager";
import { useAppStore } from "../../stores/useAppStore";
import { getTerminalTheme } from "../../utils/theme";
import { getHotkeyLabel } from "../../hotkeys/display";
import { isMacHotkeyPlatform } from "../../hotkeys/platform";
import {
  createTerminalTab,
  listTerminalTabs,
  openUrl,
  spawnPty,
  writePty,
  resizePty,
  closePty,
  startAgentTaskTail,
  stopAgentTaskTail,
} from "../../services/tauri";
import { selectTerminalViewActive } from "../../stores/slices/terminalSlice";
import { stripTerminalTabs } from "./terminalStripTabs";
import {
  closeStripTerminalTab,
  currentStripTerminalTabs,
  openNewTerminalTab,
  terminalFocusGuard,
  toggleTerminalView,
  waitForWorkspaceEnvironment,
} from "./terminalTabActions";
import {
  shouldStopTerminalEventPropagation,
  terminalKeyAction,
  type TerminalKeyAction,
} from "./terminalShortcuts";
import {
  countLeaves,
  findLeaf,
  neighborLeaf,
  shouldFocusLeaf,
} from "../../stores/terminalPaneTree";
import { trimSelectionTrailingWhitespace } from "./terminalSelection";
import {
  focusActiveTerminal,
  focusChatPrompt,
} from "../../utils/focusTargets";
import { TerminalEnvOverlay } from "./TerminalEnvOverlay";
import { TerminalPaneTree } from "./TerminalPaneTree";
import { TerminalSearchBar } from "./TerminalSearchBar";
import type { TerminalTab } from "../../types/terminal";
import {
  collectNeededLeaves,
  diffLeaves,
  type LeafInstanceSnapshot,
  type NeededLeaf,
} from "./terminalLeafManager";
import {
  shouldForwardPtyResize,
  type PtySizeSnapshot,
} from "./terminalPtyResize";
import {
  bufferEarlyPtyOutput,
  flushEarlyPtyOutput,
  type EarlyPtyOutputBuffer,
  type PtyOutputPayload,
} from "./terminalPtyOutputBuffer";
import {
  AttachmentContextMenu,
  type AttachmentContextMenuItem,
} from "../chat/AttachmentContextMenu";
import { adjustTerminalFontSize } from "../../utils/fontSettings";
import { reclaimScrollLines } from "./terminalReclaim";
import { holdsTerminalsClosedForRunWake, noteRunWakeOpen } from "./terminalRunWake";
import "@xterm/xterm/css/xterm.css";
import styles from "./TerminalPanel.module.css";

interface AgentTaskOutputPayload {
  tab_id: number;
  data: number[];
  reset?: boolean;
}

const terminalInputEncoder = new TextEncoder();
const terminalContextMenuOptions = { capture: true };

function encodeTerminalCommand(command: string): number[] {
  const normalized = command.replace(/\r?\n/g, "\r");
  const withReturn = normalized.endsWith("\r") ? normalized : `${normalized}\r`;
  return Array.from(terminalInputEncoder.encode(withReturn));
}

// Per-leaf xterm + PTY handle. The container is a detached <div> that we
// appendChild into whichever target div the pane tree currently emits for
// this leafId — that's the trick that keeps xterm alive across splits.
interface LeafInstance {
  leafId: string;
  tabId: number;
  workspaceId: string;
  worktreePath: string;
  container: HTMLDivElement;
  term: Terminal;
  fit: FitAddon;
  search: SearchAddon;
  ptyId: number;
  isAgentTask: boolean;
  agentTaskTailPath: string | null;
  unlisten: (() => void) | null;
  resizeObserver: ResizeObserver;
  fitTimer: ReturnType<typeof setTimeout> | null;
  reclaimTimer: ReturnType<typeof setTimeout> | null;
  reclaimDisposer: (() => void) | null;
  handleCopy: (ev: ClipboardEvent) => void;
  handleContextMenu: (ev: MouseEvent) => void;
  keyHandler: (ev: KeyboardEvent) => boolean;
  lastPtySize: PtySizeSnapshot | null;
}

function safeFit(inst: LeafInstance) {
  if (inst.container.clientHeight > 0 && inst.container.clientWidth > 0) {
    inst.fit.fit();
  }
}

// Claudette scales the whole UI by setting `zoom` on <html> (theme.ts ::
// applyUserFonts). xterm.js measures cell height with `offsetHeight`
// (layout pixels, unzoomed) but mouse events and getBoundingClientRect
// return zoomed pixels — every click is then off by the zoom factor and
// selection / WebLinksAddon hits land on the wrong row (issue 547).
//
// Fix: undo the page zoom on the terminal container so xterm's subtree
// runs at 1:1 between layout and viewport coords, then bump the xterm
// font-size by the same factor so the terminal still renders at the
// user's chosen visual size. Returns 1 when no zoom is set, in which
// case the helpers below are no-ops.
function getRootZoom(): number {
  const z = parseFloat(document.documentElement.style.zoom);
  return Number.isFinite(z) && z > 0 ? z : 1;
}

function applyZoomCompensation(inst: LeafInstance, rootZoom: number, baseFontSize: number) {
  inst.container.style.zoom = rootZoom === 1 ? "" : String(1 / rootZoom);
  inst.term.options.fontSize = baseFontSize * rootZoom;
}

// A split triggers SIGWINCH on the underlying PTY; many shells (zsh + zle's
// `reset-prompt`, p10k, starship's zle-line-init, etc.) respond by moving the
// cursor to (0,0) and emitting `\e[J`, which clears the visible viewport and
// redraws the prompt at the top. Scrollback is preserved, but the user sees
// an empty pane with a lone prompt at the top — which reads as "the split
// truncated my output".
//
// We can't stop the shell from doing that, but we can compensate after the
// fact: once the redraw has settled, if the cursor landed high in the
// viewport while scrollback exists below the visible window, scroll the
// display up so the cursor sits near the bottom of the viewport and the
// preceding history is visible again.
// One-stop helper for the "scroll the display immediately, not on the next
// animation frame" path we need after a split-driven reparent. The public
// `Terminal.scrollLines` API dispatches through xterm's viewport smooth-scroll
// animator; when the host div has just been re-attached to a different parent
// the viewport's scrollable element isn't fully laid out yet and the call is
// swallowed without moving `buffer.ydisp`. `_core._bufferService.scrollLines`
// mutates `ydisp` synchronously, which is the behaviour we actually want.
//
// `_core` is a private implementation detail of xterm. It has been stable
// across the 5.x line (see `xterm/src/common/services/BufferService.ts`), but
// is not part of the published API and may move on a major xterm upgrade.
// This single helper is the only place that reaches into `_core`; if it ever
// breaks, the fallback below keeps behaviour correct (just not synchronous)
// until we wire up a public-API alternative.
interface XtermInternals {
  _core?: {
    _bufferService?: {
      scrollLines(disp: number, suppressScrollEvent?: boolean): void;
    };
  };
}

function scrollLinesImmediate(term: Terminal, lines: number): void {
  const bs = (term as unknown as XtermInternals)._core?._bufferService;
  if (bs) bs.scrollLines(lines);
  else term.scrollLines(lines);
}

// Push the current visible rows into scrollback by writing newlines
// directly to the xterm buffer. Why: when a pane is resized the shell
// gets SIGWINCH and its prompt-redraw handler (zle `reset-prompt`,
// powerlevel10k, starship's equivalent) typically emits \e[H\e[J —
// cursor home then erase-to-end-of-display. Per VT spec, xterm erases
// those visible rows in place and does NOT copy them to scrollback, so
// everything the user was looking at a moment ago is destroyed. By
// injecting blank lines ahead of the shell's redraw we make the erase
// target a freshly-blank viewport while the real content slides safely
// up into scrollback. The injection is synchronous inside
// useLayoutEffect, whereas the shell's response arrives via an async
// pty-output event — so the ordering is guaranteed.
//
// Two subtleties that matter for UX:
//   - Only preserve the rows that actually have content. A pane whose
//     viewport is mostly blank (e.g., right after a previous split
//     where the shell has only re-drawn its prompt at the top) would
//     otherwise have a full viewport's worth of blanks appended to
//     scrollback on every split — scrollback bloat the user perceives
//     as "extra spaces with each further split".
//   - Don't push the cursor's own row (the shell's current prompt
//     line) into scrollback. The shell will redraw the prompt at the
//     new viewport's top on SIGWINCH; if we leave the current prompt
//     row in place at new viewport row 0 the redraw overwrites it
//     cleanly, rather than leaving the pre-split prompt stranded in
//     scrollback as a duplicate immediately above the new one.
function padViewportIntoScrollback(inst: LeafInstance) {
  const rows = inst.term.rows;
  if (rows <= 0) return;
  const buf = inst.term.buffer.active;
  // Walk the viewport bottom-up to find the last row with any
  // non-whitespace content. Everything from row 0 through that row is
  // what we need to preserve; rows below are already blank and the
  // shell's \e[J will erase them without data loss.
  let lastContentY = -1;
  for (let y = rows - 1; y >= 0; y--) {
    const line = buf.getLine(buf.baseY + y);
    if (line && line.translateToString(true).length > 0) {
      lastContentY = y;
      break;
    }
  }
  if (lastContentY < 0) return;
  // Scroll by lastContentY — NOT lastContentY + 1. That leaves the
  // final non-blank row in the viewport for the shell's imminent
  // redraw to overwrite in place. For common single-line prompts,
  // that cleanly eliminates what would otherwise be a "duplicate
  // prompt" in scrollback; for multi-line prompts (e.g. starship's
  // line + input-line pair) it reduces the duplicate to a single row
  // rather than burying the full prompt block above the new one.
  //
  // Using the content-row count rather than the full viewport height
  // avoids appending a viewport's worth of blank rows to scrollback
  // each time we split a pane whose viewport has already been
  // redrawn small (e.g. after a previous split).
  const scrolls = lastContentY;
  if (scrolls <= 0) return;
  const moves = Math.max(0, rows - 1 - buf.cursorY);
  inst.term.write("\r" + "\n".repeat(moves + scrolls));
}

function scheduleReclaimHistory(inst: LeafInstance) {
  if (inst.reclaimDisposer) {
    inst.reclaimDisposer();
    inst.reclaimDisposer = null;
  }
  if (inst.reclaimTimer) clearTimeout(inst.reclaimTimer);

  const tryReclaim = (): boolean => {
    const buf = inst.term.buffer.active;
    const lines = reclaimScrollLines({
      rows: inst.term.rows,
      cursorY: buf.cursorY,
      baseY: buf.baseY,
    });
    if (lines < 0) {
      scrollLinesImmediate(inst.term, lines);
      return true;
    }
    return false;
  };

  // The shell's SIGWINCH response arrives asynchronously via pty-output;
  // its timing is a race we can't pin down (hundreds of ms on a cold zsh,
  // sub-20ms on warm runs). Hook onCursorMove and evaluate after every
  // cursor update until the condition fires once, then stop.
  const sub = inst.term.onCursorMove(() => {
    if (tryReclaim()) {
      sub.dispose();
      inst.reclaimDisposer = null;
      if (inst.reclaimTimer) {
        clearTimeout(inst.reclaimTimer);
        inst.reclaimTimer = null;
      }
    }
  });
  inst.reclaimDisposer = () => sub.dispose();
  // Belt-and-suspenders: drop the listener after a second regardless, so
  // we don't keep reacting to unrelated cursor moves far after the split.
  inst.reclaimTimer = setTimeout(() => {
    inst.reclaimTimer = null;
    sub.dispose();
    inst.reclaimDisposer = null;
  }, 1000);
}

function closePtyBestEffort(ptyId: number) {
  void closePty(ptyId).catch((err) => {
    console.error(`Failed to close PTY ${ptyId} during teardown:`, err);
  });
}

function stopAgentTaskTailBestEffort(tabId: number) {
  void stopAgentTaskTail(tabId).catch((err) => {
    console.error(`Failed to stop agent task tail ${tabId}:`, err);
  });
}

function forwardPtyResize(
  inst: LeafInstance,
  nextSize: PtySizeSnapshot = { cols: inst.term.cols, rows: inst.term.rows },
) {
  if (inst.ptyId < 0) return;
  if (!shouldForwardPtyResize(inst.lastPtySize, nextSize)) return;
  inst.lastPtySize = nextSize;
  void resizePty(inst.ptyId, nextSize.cols, nextSize.rows).catch((err) => {
    console.error(`Failed to resize PTY ${inst.ptyId}:`, err);
    const lastSize = inst.lastPtySize;
    if (
      lastSize &&
      lastSize.cols === nextSize.cols &&
      lastSize.rows === nextSize.rows
    ) {
      inst.lastPtySize = null;
    }
  });
}

/**
 * TerminalPanel owns the xterm/PTY lifecycle for every pane across every
 * tab. The Zustand `terminalPaneTrees` map provides the layout; this
 * component reconciles instances against that layout.
 *
 * The xterm host divs are NOT children of any React-rendered component.
 * Each render, a useLayoutEffect walks the DOM, finds target divs emitted
 * by TerminalPaneTree (`[data-pane-target={leafId}]`), and appendChilds
 * the host into the right target. That means rewriting the tree (split,
 * close, reparent) does not destroy xterm — it just moves the host div to
 * a new target. The `terminalLeafManager.ts` module contains the pure
 * diff helpers that drive this, and its tests pin down the invariant that
 * a split never tears down an existing instance.
 */
export const TerminalPanel = memo(function TerminalPanel() {
  const { t } = useTranslation();
  const selectedWorkspaceId = useAppStore((s) => s.selectedWorkspaceId);
  const workspaces = useAppStore((s) => s.workspaces);
  const terminalTabs = useAppStore((s) => s.terminalTabs);
  const pendingTerminalCommands = useAppStore((s) => s.pendingTerminalCommands);
  const activeTerminalTabId = useAppStore((s) =>
    s.selectedWorkspaceId ? s.activeTerminalTabId[s.selectedWorkspaceId] ?? null : null,
  );
  const setTerminalTabs = useAppStore((s) => s.setTerminalTabs);
  const addTerminalTab = useAppStore((s) => s.addTerminalTab);
  const completeTerminalCommand = useAppStore((s) => s.completeTerminalCommand);
  const setActiveTerminalTab = useAppStore((s) => s.setActiveTerminalTab);
  const selectTerminalTab = useAppStore((s) => s.selectTerminalTab);
  // "Visible" now means the selected workspace's terminal view is the main
  // pane (a terminal tab is selected in the workspace tab strip).
  const terminalPanelVisible = useAppStore(selectTerminalViewActive);
  const revealedTerminalTabIds = useAppStore((s) =>
    s.selectedWorkspaceId ? s.revealedTerminalTabIds[s.selectedWorkspaceId] : undefined,
  );
  const claudetteTerminalEnabled = useAppStore(
    (s) => s.claudetteTerminalEnabled,
  );
  const terminalPaneTrees = useAppStore((s) => s.terminalPaneTrees);
  const activeTerminalPaneId = useAppStore((s) => s.activeTerminalPaneId);
  const ensurePaneTree = useAppStore((s) => s.ensurePaneTree);
  const splitPane = useAppStore((s) => s.splitPane);
  const closePane = useAppStore((s) => s.closePane);
  const keybindings = useAppStore((s) => s.keybindings);
  const setActivePane = useAppStore((s) => s.setActivePane);
  const setPaneSizes = useAppStore((s) => s.setPaneSizes);
  const setPanePtyId = useAppStore((s) => s.setPanePtyId);
  const detachPanePty = useAppStore((s) => s.detachPanePty);
  const setPaneSpawnError = useAppStore((s) => s.setPaneSpawnError);
  const terminalFontSize = useAppStore((s) => s.terminalFontSize);
  const hotkeyIsMac = isMacHotkeyPlatform();
  const fontFamilyMono = useAppStore((s) => s.fontFamilyMono);
  const currentThemeId = useAppStore((s) => s.currentThemeId);
  const uiFontSize = useAppStore((s) => s.uiFontSize);
  const [contextMenu, setContextMenu] = useState<{
    x: number;
    y: number;
    tabId: number;
    leafId?: string;
    hasSelection?: boolean;
  } | null>(null);
  // Per-panel search bar visibility + query. State is panel-local rather than
  // panel-per-pane: the bar lives at the top of the visible pane, so there
  // is exactly one bar in flight at a time. The query string survives close
  // → re-open within the same session so re-firing Cmd+F doesn't lose what
  // the user just typed.
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  // Bumped on every Cmd+F press so the search bar re-focuses (and selects)
  // its input even when the bar is already open. Without this, hitting
  // Cmd+F after clicking back into the pane would feel like a no-op.
  const [searchFocusToken, setSearchFocusToken] = useState(0);

  const autoCreatedRef = useRef<string | null>(null);
  // Tracks the last (tabId, leafId, visible) tuple we applied keyboard
  // focus for. The layout effect below re-runs whenever any of its deps
  // change — including unrelated state like a workspace's agent_status —
  // so we gate the focus side-effect on this identity changing. Without
  // this gate, an agent finishing (which updates workspaces) would yank
  // focus out of the chat composer into the terminal.
  const lastFocusKeyRef = useRef<string | null>(null);
  // Tab ids whose shells have been started this session. Tabs now load as
  // soon as a workspace is selected (the strip lists them), so a tab only
  // gets its xterm and PTY once it is first shown, or a queued command
  // targets it. Selecting a workspace never spawns shells (or a `nix
  // develop`) for terminals nobody opened.
  const [shownTabIds, setShownTabIds] = useState<ReadonlySet<number>>(() => new Set());
  const markTabShown = useCallback((tabId: number) => {
    setShownTabIds((prev) => (prev.has(tabId) ? prev : new Set(prev).add(tabId)));
  }, []);
  // Run-wake markers the user has opened (see terminalRunWake.ts).
  const runWakeOpensRef = useRef(new Map<string, string>());
  const dispatchingTerminalCommandRef = useRef(false);
  const [terminalCommandDrainTick, setTerminalCommandDrainTick] = useState(0);
  const selectedWorkspaceIdRef = useRef(selectedWorkspaceId);
  useEffect(() => {
    selectedWorkspaceIdRef.current = selectedWorkspaceId;
  }, [selectedWorkspaceId]);
  const activeTerminalTabIdRef = useRef(activeTerminalTabId);
  useEffect(() => {
    activeTerminalTabIdRef.current = activeTerminalTabId;
  }, [activeTerminalTabId]);

  // The selected workspace's tabs as its tab strip shows them. A hidden
  // Claudette terminal gets no pane tree, so no xterm or tail runs for it
  // until it is revealed.
  const tabs = useMemo(
    () =>
      selectedWorkspaceId
        ? stripTerminalTabs(
            terminalTabs[selectedWorkspaceId],
            revealedTerminalTabIds,
            claudetteTerminalEnabled,
          )
        : [],
    [claudetteTerminalEnabled, revealedTerminalTabIds, selectedWorkspaceId, terminalTabs],
  );

  const handleCreateTab = useCallback(async () => {
    const wsId = selectedWorkspaceIdRef.current;
    if (!wsId) return;
    await openNewTerminalTab(wsId);
  }, []);

  const handleCloseTab = useCallback(
    async (tabId: number) => {
      if (!selectedWorkspaceId) return;
      await closeStripTerminalTab(selectedWorkspaceId, tabId);
    },
    [selectedWorkspaceId],
  );

  const dispatchTerminalCommand = useCallback(
    async (queued: { id: string; workspaceId: string; command: string }) => {
      await waitForWorkspaceEnvironment(queued.workspaceId);
      let tabs = useAppStore.getState().terminalTabs[queued.workspaceId] ?? null;
      if (!tabs) {
        tabs = await listTerminalTabs(queued.workspaceId);
        setTerminalTabs(queued.workspaceId, tabs);
      }

      const activeTabId = useAppStore.getState().activeTerminalTabId[queued.workspaceId];
      // Run in a shell the strip already shows; a row the user never opened
      // (an old auto-created "Terminal 1") is not reused behind their back.
      const ptyTabs = currentStripTerminalTabs(queued.workspaceId).filter(
        (tab) => tab.kind !== "agent_task",
      );
      let target =
        ptyTabs.find((tab) => tab.id === activeTabId) ??
        ptyTabs[0];
      if (!target) {
        target = await createTerminalTab(queued.workspaceId);
        addTerminalTab(queued.workspaceId, target);
      } else {
        selectTerminalTab(queued.workspaceId, target.id);
      }

      ensurePaneTree(target.id);
      markTabShown(target.id);

      for (let attempt = 0; attempt < 80; attempt += 1) {
        const state = useAppStore.getState();
        const tree = state.terminalPaneTrees[target.id];
        if (tree) {
          const activePaneId = state.activeTerminalPaneId[target.id];
          const leaf =
            (activePaneId ? findLeaf(tree, activePaneId) : null) ??
            (tree.kind === "leaf" ? tree : null);
          if (leaf?.ptyId != null) {
            await writePty(leaf.ptyId, encodeTerminalCommand(queued.command));
            completeTerminalCommand(queued.id);
            if (state.selectedWorkspaceId === queued.workspaceId) {
              requestAnimationFrame(() => focusActiveTerminal());
            }
            return;
          }
        }
        await new Promise((resolve) => setTimeout(resolve, 100));
      }

      completeTerminalCommand(queued.id);
      console.error("Timed out waiting for terminal PTY to run command:", queued.command);
    },
    [
      addTerminalTab,
      completeTerminalCommand,
      ensurePaneTree,
      markTabShown,
      selectTerminalTab,
      setTerminalTabs,
    ],
  );

  useEffect(() => {
    if (dispatchingTerminalCommandRef.current) return;
    if (pendingTerminalCommands.length === 0) return;

    dispatchingTerminalCommandRef.current = true;
    (async () => {
      while (true) {
        const queued = useAppStore.getState().pendingTerminalCommands[0];
        if (!queued) break;
        try {
          await dispatchTerminalCommand(queued);
        } catch (err) {
          completeTerminalCommand(queued.id);
          console.error("Failed to run terminal command:", err);
        }
      }
    })()
      .finally(() => {
        dispatchingTerminalCommandRef.current = false;
        if (useAppStore.getState().pendingTerminalCommands.length > 0) {
          requestAnimationFrame(() => {
            setTerminalCommandDrainTick((tick) => tick + 1);
          });
        }
      })
      .catch((err) => console.error("Failed to drain terminal commands:", err));
  }, [
    completeTerminalCommand,
    dispatchTerminalCommand,
    pendingTerminalCommands,
    terminalCommandDrainTick,
  ]);

  // Load the selected workspace's terminal tabs so the tab strip can list
  // them. Nothing is created here: a workspace with no terminals shows
  // none. The Claudette terminal row the backend keeps for every workspace
  // stays out of the strip until a setup script (or the Agents panel)
  // reveals it.
  useEffect(() => {
    if (!selectedWorkspaceId) return;
    const wsId = selectedWorkspaceId;
    let cancelled = false;
    listTerminalTabs(wsId)
      .then((loaded) => {
        if (cancelled) return;
        setTerminalTabs(wsId, loaded);
      })
      .catch((err) => console.error("Failed to load terminal tabs:", err));
    return () => {
      cancelled = true;
    };
  }, [selectedWorkspaceId, setTerminalTabs]);

  // Keep the terminal view pointed at a tab the strip shows. With nothing
  // to show (the view was turned on for a workspace with no terminals, from
  // the hotkey, the toggle or the Agents panel), open a shell once.
  useEffect(() => {
    if (!selectedWorkspaceId || !terminalPanelVisible) {
      autoCreatedRef.current = null;
      return;
    }
    const wsId = selectedWorkspaceId;
    if (!terminalTabs[wsId]) return; // still loading
    if (tabs.length === 0) {
      if (autoCreatedRef.current === wsId) return;
      autoCreatedRef.current = wsId;
      void openNewTerminalTab(wsId);
      return;
    }
    if (activeTerminalTabId == null || !tabs.some((t) => t.id === activeTerminalTabId)) {
      setActiveTerminalTab(wsId, tabs[0].id);
    }
  }, [
    selectedWorkspaceId,
    terminalPanelVisible,
    terminalTabs,
    tabs,
    activeTerminalTabId,
    setActiveTerminalTab,
  ]);

  useEffect(() => {
    if (terminalPanelVisible && activeTerminalTabId != null) markTabShown(activeTerminalTabId);
  }, [terminalPanelVisible, activeTerminalTabId, markTabShown]);

  // Ensure every tab has a pane tree (ephemeral counterpart to the DB tabs).
  useEffect(() => {
    for (const tab of tabs) ensurePaneTree(tab.id);
  }, [tabs, ensurePaneTree]);

  // --- imperative xterm/PTY instance management ---------------------------

  const instancesRef = useRef<Map<string, LeafInstance>>(new Map());

  // Stable "latest handler" reference for the key event handler. The
  // attachCustomKeyEventHandler closure captures this ref on instance
  // creation so the freshly-registered shortcuts keep firing even if
  // callbacks in this component identity-change between renders.
  const keyHandlerRef = useRef<(ev: KeyboardEvent) => boolean>(() => true);

  const handleActivatePane = useCallback(
    (leafId: string) => {
      const tabId = activeTerminalTabIdRef.current;
      if (!tabId) return;
      setActivePane(tabId, leafId);
    },
    [setActivePane],
  );

  const handleAction = useCallback(
    (action: Exclude<TerminalKeyAction, null>) => {
      const wsId = selectedWorkspaceIdRef.current;
      const tabId = activeTerminalTabIdRef.current;
      if (!wsId || !tabId) return;
      const state = useAppStore.getState();
      const activePaneId = state.activeTerminalPaneId[tabId] ?? null;

      switch (action.kind) {
        case "cycle":
          // Terminals share the workspace tab strip with chats, diffs and
          // files, so the terminal's tab-cycle keys walk the whole strip.
          // Landing on a non-terminal tab hides this terminal; hand focus
          // to the chat composer rather than leave it in a hidden xterm.
          useAppStore.getState().cycleWorkspaceTab(action.direction);
          requestAnimationFrame(() => {
            if (!selectTerminalViewActive(useAppStore.getState())) focusChatPrompt();
          });
          return;
        case "new-tab":
          void handleCreateTab();
          return;
        case "toggle-panel":
          // Leaves the terminal view for the chat (the view is showing,
          // since a terminal has focus).
          void toggleTerminalView().then(() => {
            requestAnimationFrame(() => {
              if (selectTerminalViewActive(useAppStore.getState())) focusActiveTerminal();
              else focusChatPrompt();
            });
          });
          return;
        case "focus-chat":
          focusChatPrompt();
          return;
        case "split-pane": {
          if (!activePaneId) return;
          const activeTab = (state.terminalTabs[wsId] ?? []).find((t) => t.id === tabId);
          if (activeTab?.kind === "agent_task") return;
          splitPane(tabId, activePaneId, action.direction);
          return;
        }
        case "close-pane": {
          if (!activePaneId) return;
          const promoted = closePane(tabId, activePaneId);
          if (promoted) return;
          // `closePane` returns null both for "this was the sole leaf"
          // (we should close the tab) AND for "no-op: tree missing or
          // stale activePaneId" (we should NOT close the tab). Only fall
          // through to close-tab when the tree genuinely has a single
          // leaf remaining — otherwise a stale id would silently nuke a
          // tab full of panes.
          const tree = state.terminalPaneTrees[tabId];
          if (tree && countLeaves(tree) === 1) void handleCloseTab(tabId);
          return;
        }
        case "focus-pane": {
          if (!activePaneId) return;
          const tree = state.terminalPaneTrees[tabId];
          if (!tree) return;
          const next = neighborLeaf(tree, activePaneId, action.direction);
          if (next) setActivePane(tabId, next);
          return;
        }
        case "zoom":
          if (action.scope === "terminal") {
            adjustTerminalFontSize(action.direction === "in" ? 1 : -1);
          }
          return;
        case "copy": {
          const copyInst = activePaneId ? instancesRef.current.get(activePaneId) : null;
          if (!copyInst?.term.hasSelection()) return;
          const copyText = trimSelectionTrailingWhitespace(copyInst.term.getSelection());
          void clipboardWriteText(copyText)
            .then(() => { copyInst.term.clearSelection(); })
            .catch(() => {});
          return;
        }
        case "paste": {
          const pasteInst = activePaneId ? instancesRef.current.get(activePaneId) : null;
          if (!pasteInst) return;
          void clipboardReadText()
            .then((text) => { if (text) pasteInst.term.paste(text); })
            .catch(() => {});
          return;
        }
        case "open-search": {
          setSearchOpen(true);
          // Re-focus the input even when the bar is already open — the user
          // may have clicked back into the pane between Cmd+F presses.
          setSearchFocusToken((token) => token + 1);
          return;
        }
      }
    },
    [
      handleCloseTab,
      handleCreateTab,
      splitPane,
      closePane,
      setActivePane,
    ],
  );

  // Rebuild keyHandlerRef whenever handleAction changes — xterm's
  // attachCustomKeyEventHandler captures keyHandlerRef by closure, so this
  // is effectively zero-cost updating.
  useEffect(() => {
    keyHandlerRef.current = (ev: KeyboardEvent): boolean => {
      const action = terminalKeyAction(ev, useAppStore.getState().keybindings);
      if (!action) {
        if (shouldStopTerminalEventPropagation(ev)) {
          ev.stopImmediatePropagation();
          ev.stopPropagation();
        }
        return true;
      }
      // Always consume the copy key so Ctrl+Shift+C (Linux/Windows) never
      // reaches the PTY — xterm encodes Ctrl+letter regardless of Shift, so
      // forwarding could produce 0x03 (SIGINT). Without a selection we still
      // intercept but skip the clipboard write.
      if (action.kind === "copy") {
        const tabId = activeTerminalTabIdRef.current;
        const activePaneId = tabId
          ? (useAppStore.getState().activeTerminalPaneId[tabId] ?? null)
          : null;
        const inst = activePaneId ? instancesRef.current.get(activePaneId) : null;
        if (!inst?.term.hasSelection()) {
          ev.preventDefault();
          ev.stopImmediatePropagation();
          return false;
        }
      }
      ev.preventDefault();
      if (action.kind === "zoom" && action.scope === "ui") return false;
      ev.stopImmediatePropagation();
      handleAction(action);
      return false;
    };
  }, [handleAction]);

  const createInstance = useCallback(
    (spec: NeededLeaf): LeafInstance => {
      const container = document.createElement("div");
      container.style.width = "100%";
      container.style.height = "100%";
      const rootZoom = getRootZoom();
      if (rootZoom !== 1) container.style.zoom = String(1 / rootZoom);

      const monoFont =
        getComputedStyle(document.documentElement)
          .getPropertyValue("--font-mono")
          .trim() || "monospace";
      const term = new Terminal({
        fontSize: terminalFontSize * rootZoom,
        fontFamily: monoFont,
        theme: getTerminalTheme(),
        // Unlock `term.unicode.activeVersion`, which the Unicode 11 addon
        // below needs to register Unicode 11+ width rules. Required as of
        // xterm.js v5+; without it, switching versions throws.
        allowProposedApi: true,
      });
      const fit = new FitAddon();
      const links = new WebLinksAddon((_event, url) => {
        void openUrl(url);
      });
      // Search addon: surfaces decorations for matches in scrollback and
      // exposes findNext/findPrevious + onDidChangeResults. Match colors
      // come from the active theme's --terminal-search-* tokens (see
      // theme.css). Each pane gets its own addon — searches are scoped
      // to a single xterm buffer, so we cannot share one across panes.
      const search = new SearchAddon();
      term.loadAddon(fit);
      term.loadAddon(links);
      term.loadAddon(search);
      // xterm.js defaults to Unicode 6 width tables, where most emoji
      // (including starship's status glyphs — 💀, 🔋, etc.) are 1 cell.
      // PSReadLine, ConPTY, Windows Terminal, iTerm2, and pretty much
      // every modern shell consider those same emoji 2 cells. The
      // disagreement shifts the cursor by 1 column for every wide-glyph
      // prompt character; when PSReadLine then re-renders the input line
      // after each keystroke (syntax highlight / predictive intellisense),
      // the first re-render writes at the wrong column and leaves a
      // 1-cell-shifted "ghost" copy of the first typed character — the
      // user-visible symptom is "typing `clear` shows `cclear`" with
      // PSReadLine's actual buffer unaffected. Activating Unicode 11 width
      // rules makes xterm.js agree with PSReadLine on glyph widths.
      term.loadAddon(new Unicode11Addon());
      term.unicode.activeVersion = "11";

      const keyHandler = (ev: KeyboardEvent): boolean =>
        keyHandlerRef.current(ev);
      term.attachCustomKeyEventHandler(keyHandler);
      term.open(container);

      const handleCopy = (ev: ClipboardEvent) => {
        if (!term.hasSelection()) return;
        const { clipboardData } = ev;
        if (!clipboardData) return;
        ev.preventDefault();
        clipboardData.setData(
          "text/plain",
          trimSelectionTrailingWhitespace(term.getSelection()),
        );
      };
      container.addEventListener("copy", handleCopy);
      const handleContextMenu = (ev: MouseEvent) => {
        ev.preventDefault();
        ev.stopPropagation();
        setContextMenu({
          x: ev.clientX,
          y: ev.clientY,
          tabId: spec.tabId,
          leafId: spec.leafId,
          hasSelection: term.hasSelection(),
        });
      };
      container.addEventListener(
        "contextmenu",
        handleContextMenu,
        terminalContextMenuOptions,
      );

      let currentInst: LeafInstance | null = null;
      const resizeObserver = new ResizeObserver(() => {
        const inst = currentInst;
        if (!inst) return;
        if (inst.fitTimer) clearTimeout(inst.fitTimer);
        inst.fitTimer = setTimeout(() => safeFit(inst), 150);
      });
      const inst: LeafInstance = {
        leafId: spec.leafId,
        tabId: spec.tabId,
        workspaceId: spec.workspaceId,
        worktreePath: spec.worktreePath,
        container,
        term,
        fit,
        search,
        ptyId: -1,
        isAgentTask:
          Object.values(terminalTabs)
            .flat()
            .find((tab) => tab.id === spec.tabId)?.kind === "agent_task",
        agentTaskTailPath: null,
        unlisten: null,
        fitTimer: null,
        reclaimTimer: null,
        reclaimDisposer: null,
        handleCopy,
        handleContextMenu,
        keyHandler,
        lastPtySize: null,
        resizeObserver,
      };
      currentInst = inst;
      inst.resizeObserver.observe(container);

      if (inst.isAgentTask) {
        term.options.cursorBlink = false;
        safeFit(inst);
        return inst;
      }

      // Spawn the PTY asynchronously. If the instance has been destroyed
      // by the time we resolve, close the PTY we just spawned and bail.
      (async () => {
        try {
          let ptyId: number | null = null;
          const earlyOutput: EarlyPtyOutputBuffer = new Map();
          const existingPtyIds = new Set(
            Array.from(instancesRef.current.values())
              .map((existing) => existing.ptyId)
              .filter((existingPtyId) => existingPtyId >= 0),
          );
          const rawUnlisten = await listen<PtyOutputPayload>(
            "pty-output",
            (event) => {
              if (ptyId === null) {
                if (existingPtyIds.has(event.payload.pty_id)) return;
                bufferEarlyPtyOutput(earlyOutput, event.payload);
                return;
              }
              if (event.payload.pty_id === ptyId) {
                term.write(new Uint8Array(event.payload.data));
              }
            },
          );
          let disposed = false;
          const unlistenFn = () => {
            if (disposed) return;
            disposed = true;
            earlyOutput.clear();
            rawUnlisten();
          };
          if (instancesRef.current.get(spec.leafId) !== inst) {
            unlistenFn();
            return;
          }
          inst.unlisten = unlistenFn;

          const state = useAppStore.getState();
          const currentWs = state.workspaces.find(
            (w) => w.id === spec.workspaceId,
          );
          const currentRepo = currentWs
            ? state.repositories.find((r) => r.id === currentWs.repository_id)
            : undefined;
          const defaults = state.defaultBranches;
          await waitForWorkspaceEnvironment(spec.workspaceId);
          const spawnedPtyId = await spawnPty(
            spec.worktreePath,
            currentWs?.name ?? "",
            spec.workspaceId,
            currentRepo?.path ?? "",
            currentWs ? (defaults[currentWs.repository_id] ?? "main") : "main",
            currentWs?.branch_name ?? "",
          );
          const stillExists = instancesRef.current.get(spec.leafId);
          if (stillExists !== inst) {
            unlistenFn();
            closePtyBestEffort(spawnedPtyId);
            return;
          }
          const activePtyId = spawnedPtyId;
          ptyId = activePtyId;
          inst.ptyId = activePtyId;
          setPanePtyId(spec.tabId, spec.leafId, activePtyId);
          flushEarlyPtyOutput(
            earlyOutput,
            activePtyId,
            (data) => term.write(new Uint8Array(data)),
          );
          earlyOutput.clear();
          if (instancesRef.current.get(spec.leafId) !== inst) {
            unlistenFn();
            closePtyBestEffort(activePtyId);
            return;
          }

          term.onData((data) => {
            const bytes = Array.from(terminalInputEncoder.encode(data));
            writePty(activePtyId, bytes);
          });
          term.onResize(({ cols, rows }) => {
            forwardPtyResize(inst, { cols, rows });
          });

          safeFit(inst);
          forwardPtyResize(inst);
        } catch (e) {
          if (inst.ptyId < 0 && inst.unlisten) {
            inst.unlisten();
            inst.unlisten = null;
          }
          console.error("Failed to spawn PTY:", e);
          const msg = e instanceof Error ? e.message : String(e);
          setPaneSpawnError(spec.tabId, spec.leafId, msg);
          // Leave the instance in place so the user's retry flow works —
          // only the xterm part exists right now; the Retry button
          // destroys and re-creates the instance.
        }
      })();

      return inst;
    },
    [setContextMenu, setPanePtyId, setPaneSpawnError, terminalFontSize, terminalTabs],
  );

  const destroyInstance = useCallback((leafId: string) => {
    const inst = instancesRef.current.get(leafId);
    if (!inst) return;
    if (inst.fitTimer) clearTimeout(inst.fitTimer);
    if (inst.reclaimTimer) clearTimeout(inst.reclaimTimer);
    if (inst.reclaimDisposer) inst.reclaimDisposer();
    inst.resizeObserver.disconnect();
    inst.container.removeEventListener("copy", inst.handleCopy);
    inst.container.removeEventListener(
      "contextmenu",
      inst.handleContextMenu,
      terminalContextMenuOptions,
    );
    inst.term.dispose();
    if (inst.unlisten) inst.unlisten();
    if (inst.isAgentTask) stopAgentTaskTailBestEffort(inst.tabId);
    if (inst.ptyId >= 0) closePtyBestEffort(inst.ptyId);
    inst.container.remove();
    instancesRef.current.delete(leafId);
  }, []);

  // Reconcile instances against the tree + reparent containers. Runs
  // useLayoutEffect so the DOM mutation happens in the same frame as the
  // React render, avoiding a visible flicker.
  //
  // IMPORTANT: we collect needed leaves across EVERY workspace's tabs, not
  // just the currently-selected workspace. Otherwise switching workspaces
  // would diff the previous workspace's leaves out of `needed`, destroy
  // their instances, and close their PTYs — killing long-running commands
  // (dev server, tailing logs, etc). The target divs for other
  // workspaces' tabs are not currently rendered, so their containers sit
  // detached in memory; when the user switches back, the target divs
  // reappear and the reparent loop re-mounts them in the DOM.
  useLayoutEffect(() => {
    const tabSpecs: Array<{
      id: number;
      workspaceId: string;
      worktreePath: string;
    }> = [];
    for (const [wsId, wsTabs] of Object.entries(terminalTabs)) {
      const workspace = workspaces.find((w) => w.id === wsId);
      const worktreePath = workspace?.worktree_path;
      // A sleeping workspace needs no live terminals: leaving its leaves
      // out closes their PTYs, and waking brings fresh shells back.
      // Remote rows are skipped by the paired server, never here.
      if (!worktreePath || (workspace?.sleeping && !workspace.remote_connection_id)) continue;
      // A run wake the user hasn't opened keeps terminals closed like sleep.
      noteRunWakeOpen(
        runWakeOpensRef.current,
        workspace,
        selectedWorkspaceId,
        pendingTerminalCommands.some((c) => c.workspaceId === wsId),
      );
      if (holdsTerminalsClosedForRunWake(workspace, selectedWorkspaceId, runWakeOpensRef.current)) {
        continue;
      }
      for (const tab of wsTabs) {
        // The tab on screen counts as shown in this same pass, so it gets
        // its instance (and focus) without waiting for `markTabShown`.
        const onScreen =
          terminalPanelVisible && wsId === selectedWorkspaceId && tab.id === activeTerminalTabId;
        if (!onScreen && !shownTabIds.has(tab.id)) continue;
        tabSpecs.push({ id: tab.id, workspaceId: wsId, worktreePath });
      }
    }
    const needed = collectNeededLeaves(tabSpecs, terminalPaneTrees);

    // Build a snapshot map for diffLeaves so we stay out of the instance
    // map's imperative inner state.
    const snapshot = new Map<string, LeafInstanceSnapshot>();
    for (const [id, inst] of instancesRef.current) {
      snapshot.set(id, {
        leafId: id,
        tabId: inst.tabId,
        workspaceId: inst.workspaceId,
      });
    }
    const { toCreate, toDestroy } = diffLeaves(needed, snapshot);

    for (const leafId of toDestroy) {
      // Sleep keeps the pane but closes its PTY: detach first so the
      // resulting `pty-exit` doesn't close the pane and delete the tab.
      const inst = instancesRef.current.get(leafId);
      if (
        inst &&
        workspaces.some(
          (w) => w.id === inst.workspaceId && w.sleeping && !w.remote_connection_id,
        )
      ) {
        detachPanePty(inst.tabId, leafId);
      }
      destroyInstance(leafId);
    }
    const freshLeafIds = new Set<string>();
    for (const spec of toCreate) {
      instancesRef.current.set(spec.leafId, createInstance(spec));
      freshLeafIds.add(spec.leafId);
    }

    // Reparent each instance's container into its current target div.
    for (const spec of needed) {
      const inst = instancesRef.current.get(spec.leafId);
      if (!inst) continue;
      const selector = `[data-pane-target="${CSS.escape(spec.leafId)}"]`;
      const target = document.querySelector(selector) as HTMLElement | null;
      if (target && inst.container.parentElement !== target) {
        const prevCols = inst.term.cols;
        const prevRows = inst.term.rows;
        target.appendChild(inst.container);
        // The container may have gone from 0×0 to a real size — refit
        // immediately so the user doesn't see an 80×24 stub.
        safeFit(inst);
        forwardPtyResize(inst);
        const resized =
          inst.term.cols !== prevCols || inst.term.rows !== prevRows;
        if (freshLeafIds.has(spec.leafId)) {
          // Brand-new pane: park the cursor at the bottom so the fresh
          // prompt is visible.
          inst.term.scrollToBottom();
        } else if (resized && inst.ptyId >= 0) {
          // The shell is about to receive SIGWINCH and will typically
          // respond with \e[H\e[J (cursor home + erase to end of
          // display), which xterm implements as an in-place erase of
          // the visible rows — the user's recent output is NOT moved
          // to scrollback, it's wiped. To salvage it, synchronously
          // pad the xterm buffer with enough blank lines that the
          // current viewport content is safely above ybase before the
          // shell's redraw arrives (this injection happens on the
          // microtask queue ahead of any pty-output event). Once the
          // shell has redrawn its prompt we also slide the display up
          // so the user can see the reclaimed scrollback above it.
          padViewportIntoScrollback(inst);
          scheduleReclaimHistory(inst);
        }
      }
    }

    // Apply keyboard focus to whichever leaf the store says is active
    // for the currently-selected tab. We do this in the same
    // useLayoutEffect (rather than a separate useEffect with a deferred
    // timer) because rapid-fire state changes at startup or during a
    // split were cancelling the deferred focus calls before they could
    // run. Doing the focus synchronously here — after reparent, in the
    // same render cycle — guarantees exactly one focus attempt per
    // applied layout change.
    //
    // Gate on focus-target identity changing: this effect re-runs on
    // every workspace update too (deps include `workspaces`), and an
    // unconditional focus call would steal focus from the chat
    // composer whenever an agent finishes.
    const nextFocusedLeafId =
      terminalPanelVisible && activeTerminalTabId != null
        ? activeTerminalPaneId[activeTerminalTabId] ?? null
        : null;
    const nextFocusKey =
      terminalPanelVisible && activeTerminalTabId != null && nextFocusedLeafId
        ? `${activeTerminalTabId}:${nextFocusedLeafId}`
        : null;
    if (nextFocusKey !== null && nextFocusKey !== lastFocusKeyRef.current) {
      // Selected by arrowing along the tab strip: show it, but leave focus
      // on the strip. Record the key so a later activation still focuses.
      if (terminalFocusGuard.skipNextFocus) {
        terminalFocusGuard.skipNextFocus = false;
        lastFocusKeyRef.current = nextFocusKey;
        return;
      }
      const inst = instancesRef.current.get(nextFocusedLeafId!);
      if (
        inst &&
        shouldFocusLeaf(
          nextFocusedLeafId!,
          inst.tabId,
          activeTerminalPaneId,
          activeTerminalTabId!,
          terminalPanelVisible,
        )
      ) {
        // The helper textarea is what xterm's own click-focus
        // path uses; calling term.focus() directly can no-op on
        // the very first mount. We deliberately don't scrollToBottom
        // here — if the user was reading scrollback, clicking a pane
        // to focus it (or any other action that triggers a
        // re-focus, like a pane split that promotes a sibling)
        // should leave their scroll position alone.
        const helper = inst.container.querySelector(
          ".xterm-helper-textarea",
        ) as HTMLTextAreaElement | null;
        if (helper) helper.focus({ preventScroll: true });
        else inst.term.focus();
      }
    }
    lastFocusKeyRef.current = nextFocusKey;
  }, [
    terminalTabs,
    workspaces,
    terminalPaneTrees,
    activeTerminalPaneId,
    activeTerminalTabId,
    terminalPanelVisible,
    selectedWorkspaceId,
    pendingTerminalCommands,
    shownTabIds,
    createInstance,
    destroyInstance,
    detachPanePty,
  ]);

  useEffect(() => {
    const tabsById = new Map<number, TerminalTab>();
    for (const wsTabs of Object.values(terminalTabs)) {
      for (const tab of wsTabs) tabsById.set(tab.id, tab);
    }
    for (const inst of instancesRef.current.values()) {
      if (!inst.isAgentTask) continue;
      const tab = tabsById.get(inst.tabId);
      const outputPath = tab?.output_path ?? null;
      if (!outputPath || inst.agentTaskTailPath === outputPath) continue;
      if (inst.unlisten) {
        inst.unlisten();
        inst.unlisten = null;
      }
      stopAgentTaskTailBestEffort(inst.tabId);
      inst.agentTaskTailPath = outputPath;
      inst.term.clear();
      (async () => {
        const unlistenFn = await listen<AgentTaskOutputPayload>(
          "agent-task-output",
          (event) => {
            if (event.payload.tab_id === inst.tabId) {
              if (event.payload.reset) inst.term.clear();
              if (event.payload.data.length > 0) {
                inst.term.write(new Uint8Array(event.payload.data));
              }
            }
          },
        );
        if (instancesRef.current.get(inst.leafId) !== inst) {
          unlistenFn();
          stopAgentTaskTailBestEffort(inst.tabId);
          return;
        }
        inst.unlisten = unlistenFn;
        await startAgentTaskTail(inst.tabId, outputPath);
      })().catch((err) => {
        console.error("Failed to start agent task tail:", err);
      });
    }
  }, [terminalTabs, tabs]);

  // Font / theme propagation across all live instances. uiFontSize is
  // bundled in here because it drives the page-zoom compensation: when
  // the user changes UI size, every terminal needs its container zoom
  // and effective font-size updated together (see applyZoomCompensation).
  useEffect(() => {
    const rootZoom = getRootZoom();
    for (const inst of instancesRef.current.values()) {
      applyZoomCompensation(inst, rootZoom, terminalFontSize);
      safeFit(inst);
    }
  }, [terminalFontSize, uiFontSize]);

  useEffect(() => {
    const theme = getTerminalTheme();
    const monoFont =
      getComputedStyle(document.documentElement)
        .getPropertyValue("--font-mono")
        .trim() || "monospace";
    for (const inst of instancesRef.current.values()) {
      inst.term.options.theme = theme;
      inst.term.options.fontFamily = monoFont;
      safeFit(inst);
    }
  }, [currentThemeId, fontFamilyMono]);

  // Refit on panel-visibility / tab-switch transitions. Focus is handled
  // by the dedicated active-leaf effect below, which respects the
  // per-tab active pane rather than indiscriminately focusing the first
  // xterm helper textarea it finds.
  useEffect(() => {
    if (!terminalPanelVisible) return;
    const id = requestAnimationFrame(() => {
      for (const inst of instancesRef.current.values()) {
        safeFit(inst);
      }
    });
    return () => cancelAnimationFrame(id);
  }, [terminalPanelVisible, activeTerminalTabId]);

  // Outside-click and Escape handling are owned by AttachmentContextMenu
  // (which listens for `mousedown` capture on window). A redundant
  // `pointerdown` listener here would unmount the menu before `click` fires
  // on the menu item, breaking onSelect entirely.

  const handleClearContextTerminal = useCallback(() => {
    if (!contextMenu) return;
    if (contextMenu.leafId) {
      instancesRef.current.get(contextMenu.leafId)?.term.clear();
    } else {
      for (const inst of instancesRef.current.values()) {
        if (inst.tabId === contextMenu.tabId) inst.term.clear();
      }
    }
    setContextMenu(null);
  }, [contextMenu, setContextMenu]);

  const handleCopyContextTerminal = useCallback(() => {
    if (!contextMenu?.leafId) return;
    const inst = instancesRef.current.get(contextMenu.leafId);
    if (!inst?.term.hasSelection()) { setContextMenu(null); return; }
    const text = trimSelectionTrailingWhitespace(inst.term.getSelection());
    void clipboardWriteText(text)
      .then(() => { inst.term.clearSelection(); })
      .catch(() => {});
    setContextMenu(null);
  }, [contextMenu, setContextMenu]);

  const handlePasteContextTerminal = useCallback(() => {
    if (!contextMenu?.leafId) return;
    const inst = instancesRef.current.get(contextMenu.leafId);
    if (!inst) { setContextMenu(null); return; }
    void clipboardReadText()
      .then((text) => { if (text) inst.term.paste(text); })
      .catch(() => {});
    setContextMenu(null);
  }, [contextMenu, setContextMenu]);

  const terminalContextMenuItems = useMemo<AttachmentContextMenuItem[]>(() => {
    const items: AttachmentContextMenuItem[] = [];
    const copyShortcut =
      getHotkeyLabel("terminal.copy-selection", keybindings, hotkeyIsMac) ?? undefined;
    const pasteShortcut =
      getHotkeyLabel("terminal.paste", keybindings, hotkeyIsMac) ?? undefined;
    if (contextMenu?.hasSelection) {
      items.push({
        label: t("copy"),
        shortcut: copyShortcut,
        onSelect: handleCopyContextTerminal,
      });
    }
    if (contextMenu?.leafId) {
      items.push({
        label: t("terminal_paste"),
        shortcut: pasteShortcut,
        onSelect: handlePasteContextTerminal,
      });
    }
    items.push({ label: t("terminal_clear"), onSelect: handleClearContextTerminal });
    return items;
  }, [
    contextMenu?.hasSelection,
    contextMenu?.leafId,
    keybindings,
    hotkeyIsMac,
    handleCopyContextTerminal,
    handlePasteContextTerminal,
    handleClearContextTerminal,
    t,
  ]);

  // Destroy everything on unmount.
  useEffect(() => {
    const instances = instancesRef.current;
    return () => {
      for (const leafId of [...instances.keys()]) destroyInstance(leafId);
      instances.clear();
    };
  }, [destroyInstance]);

  const handleLayout = useCallback(
    (splitId: string, sizes: [number, number]) => {
      const tabId = activeTerminalTabIdRef.current;
      if (!tabId) return;
      setPaneSizes(tabId, splitId, sizes);
      // react-resizable-panels updates layout before emitting onLayoutChanged,
      // so the ResizeObserver on every affected container will fire and
      // debounce-fit. No immediate action required here.
    },
    [setPaneSizes],
  );

  const handleRetryLeaf = useCallback(
    (leafId: string) => {
      const tabId = activeTerminalTabIdRef.current;
      if (!tabId) return;
      setPaneSpawnError(tabId, leafId, null);
      // Tear the instance down so the next useLayoutEffect recreates it.
      destroyInstance(leafId);
      // Force a re-run of the reconciliation. Updating state via
      // setPaneSpawnError above already triggers a store change, so React
      // will rerun useLayoutEffect naturally.
    },
    [setPaneSpawnError, destroyInstance],
  );

  // Tracks the leaf the search addon was last attached to. The auto-close
  // effects need this because by the time they fire, `activeTerminalPaneId`
  // already points at the NEW pane — we'd otherwise clear decorations on
  // the wrong instance (or none at all) and the highlights would linger in
  // the pane the user just navigated away from.
  const searchActiveLeafRef = useRef<string | null>(null);
  useEffect(() => {
    if (!searchOpen) {
      searchActiveLeafRef.current = null;
      return;
    }
    const tabId = activeTerminalTabId;
    const paneId = tabId ? activeTerminalPaneId[tabId] ?? null : null;
    if (paneId) searchActiveLeafRef.current = paneId;
  }, [searchOpen, activeTerminalTabId, activeTerminalPaneId]);

  const clearActiveSearchDecorations = useCallback(() => {
    const leafId = searchActiveLeafRef.current;
    if (!leafId) return;
    instancesRef.current.get(leafId)?.search.clearDecorations();
    searchActiveLeafRef.current = null;
  }, []);

  // Auto-close the search bar if the user switches to a different terminal
  // tab or hides the panel — the bar is anchored to whichever pane was
  // visible when they opened it, so leaving that context should clear it.
  useEffect(() => {
    if (!terminalPanelVisible && searchOpen) {
      clearActiveSearchDecorations();
      setSearchOpen(false);
    }
  }, [terminalPanelVisible, searchOpen, clearActiveSearchDecorations]);
  useEffect(() => {
    // Active tab / pane changing invalidates the search's addon target.
    // Closing is simpler than re-running findNext on the new pane with the
    // old query — the user can re-trigger Cmd+F if they want to keep going.
    clearActiveSearchDecorations();
    setSearchOpen(false);
  }, [activeTerminalTabId, selectedWorkspaceId, clearActiveSearchDecorations]);

  const handleCloseSearch = useCallback(() => {
    setSearchOpen(false);
    // clearActiveDecoration would only drop the current-match ring;
    // clearDecorations drops the full match set, which is what we want
    // when the bar is dismissed.
    clearActiveSearchDecorations();
    requestAnimationFrame(() => focusActiveTerminal());
  }, [clearActiveSearchDecorations]);

  // Resolve the active pane's search addon at render time so the bar always
  // operates on whichever pane currently owns focus. `searchFocusToken`
  // participates so a Cmd+F press also re-resolves — useful right after a
  // pane is created (the LeafInstance lands in instancesRef imperatively,
  // outside React state). ESLint can't see why the token is read; the read
  // is the point.
  const activeSearchAddon = useMemo<SearchAddon | null>(() => {
    void searchFocusToken;
    if (!searchOpen) return null;
    const tabId = activeTerminalTabId;
    const paneId = tabId ? activeTerminalPaneId[tabId] ?? null : null;
    const inst = paneId ? instancesRef.current.get(paneId) : null;
    return inst?.search ?? null;
  }, [searchOpen, activeTerminalTabId, activeTerminalPaneId, searchFocusToken]);

  return (
    <div className={styles.panel}>
      <TerminalEnvOverlay workspaceId={selectedWorkspaceId} />
      <div className={styles.termContainer}>
        {searchOpen && (
          <TerminalSearchBar
            addon={activeSearchAddon}
            query={searchQuery}
            onQueryChange={setSearchQuery}
            onClose={handleCloseSearch}
            focusToken={searchFocusToken}
          />
        )}
        {tabs.map((tab) => {
          const tree = terminalPaneTrees[tab.id];
          if (!tree) return null;
          const isActiveTab = tab.id === activeTerminalTabId;
          return (
            <div
              key={tab.id}
              className={styles.paneRoot}
              style={{ display: isActiveTab ? "block" : "none" }}
            >
              <TerminalPaneTree
                tabId={tab.id}
                node={tree}
                activePaneId={activeTerminalPaneId[tab.id] ?? null}
                onActivatePane={handleActivatePane}
                onLayout={handleLayout}
                onRetryLeaf={handleRetryLeaf}
              />
            </div>
          );
        })}
      </div>
      {contextMenu && (
        <AttachmentContextMenu
          x={contextMenu.x}
          y={contextMenu.y}
          items={terminalContextMenuItems}
          onClose={() => setContextMenu(null)}
        />
      )}
    </div>
  );
});

