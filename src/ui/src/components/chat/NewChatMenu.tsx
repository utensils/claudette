import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type RefObject,
} from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import {
  EMPTY_PINNED_PROMPTS,
  mergePinnedPrompts,
} from "../../stores/slices/pinnedPromptsSlice";
import { getAppSetting, openWorkspaceInApp, type PinnedPrompt } from "../../services/tauri";
import { getHotkeyLabel } from "../../hotkeys/display";
import { isMacHotkeyPlatform } from "../../hotkeys/platform";
import { preferredPrimaryApp, splitMenuApps } from "../../utils/workspaceAppsMenu";
import { viewportLayoutSize, viewportToFixed } from "../../utils/zoom";
import { clampMenuToViewport } from "../shared/contextMenuUtils";
import { MenuItem, MenuSection, MenuSurface, Icon } from "../ui";
import { useModelRegistry } from "./useModelRegistry";
import {
  deriveNewChatAgents,
  deriveNewChatOpeners,
  matchesNewChatFilter,
  newChatOpenerIconName,
  newChatPinnedPrompts,
  resolveNewChatDefaultModel,
  type NewChatAgentItem,
  type NewChatModelChoice,
  type NewChatOpenerId,
} from "./newChatMenuModel";
import { launchPinnedPromptInNewSession, resolvePinnedPromptModel } from "./pinnedPromptLaunch";
import { findModelInRegistry } from "./modelRegistry";
import { openNewTerminalTab } from "../terminal/terminalTabActions";
import styles from "./NewChatMenu.module.css";

const MENU_WIDTH = 360;

interface NewChatMenuProps {
  workspaceId: string;
  /** The "+" button: the menu opens under it and focus returns to it. */
  anchorRef: RefObject<HTMLButtonElement | null>;
  onClose: () => void;
  /** Start a chat. `null` keeps the configured default agent and model. */
  onNewChat: (model: NewChatModelChoice | null) => void;
}

/**
 * The tab strip's "+" menu: quick openers, "New chat with" one of the
 * configured agent backends (default first), pinned prompts that open
 * their own chat, and a link to agent settings. Rendered in a portal so the
 * strip's horizontal scroller can't clip it.
 */
export function NewChatMenu({ workspaceId, anchorRef, onClose, onNewChat }: NewChatMenuProps) {
  const { t } = useTranslation("chat");
  const menuRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const [query, setQuery] = useState("");
  const [position, setPosition] = useState<{ x: number; y: number } | null>(null);

  const agentBackends = useAppStore((s) => s.agentBackends);
  const defaultAgentBackendId = useAppStore((s) => s.defaultAgentBackendId);
  const alternativeBackendsEnabled = useAppStore((s) => s.alternativeBackendsEnabled);
  const codexEnabled = useAppStore((s) => s.codexEnabled);
  const antigravityEnabled = useAppStore((s) => s.antigravityEnabled);
  const keybindings = useAppStore((s) => s.keybindings);
  const detectedApps = useAppStore((s) => s.detectedApps);
  const workspaceAppsMenuShown = useAppStore((s) => s.workspaceAppsMenuShown);
  const worktreePath = useAppStore(
    (s) => s.workspaces.find((w) => w.id === workspaceId)?.worktree_path ?? null,
  );
  const repoId = useAppStore(
    (s) => s.workspaces.find((w) => w.id === workspaceId)?.repository_id ?? null,
  );
  const globalPrompts = useAppStore((s) => s.globalPinnedPrompts);
  const repoPrompts = useAppStore((s) =>
    repoId ? (s.repoPinnedPrompts[repoId] ?? EMPTY_PINNED_PROMPTS) : EMPTY_PINNED_PROMPTS,
  );
  const registry = useModelRegistry();
  const isMac = isMacHotkeyPlatform();

  // What a plain new chat opens on: the same app settings ComposerToolbar
  // reads for a session with no stored model.
  const [newChatDefault, setNewChatDefault] = useState<NewChatModelChoice | null>(null);
  useEffect(() => {
    let cancelled = false;
    Promise.all([getAppSetting("default_model"), getAppSetting("default_agent_backend")])
      .then(([model, backend]) => {
        if (!cancelled) setNewChatDefault(resolveNewChatDefaultModel(model, backend));
      })
      .catch((err) => console.error("Failed to load the default model:", err));
    return () => {
      cancelled = true;
    };
  }, []);

  const agents = useMemo(
    () =>
      deriveNewChatAgents({
        agentBackends,
        defaultAgentBackendId,
        alternativeBackendsEnabled,
        codexEnabled,
        antigravityEnabled,
        registry,
        newChatDefault,
      }),
    [
      agentBackends,
      defaultAgentBackendId,
      alternativeBackendsEnabled,
      codexEnabled,
      antigravityEnabled,
      registry,
      newChatDefault,
    ],
  );
  const editorApp = useMemo(
    () => preferredPrimaryApp(splitMenuApps(detectedApps, workspaceAppsMenuShown)),
    [detectedApps, workspaceAppsMenuShown],
  );
  const openers = deriveNewChatOpeners({
    hasWorktree: worktreePath != null,
    hasEditorApp: editorApp != null,
  });
  const pins = useMemo(
    () => newChatPinnedPrompts(mergePinnedPrompts(repoPrompts, globalPrompts, repoId)),
    [repoPrompts, globalPrompts, repoId],
  );

  const openerLabel = (id: NewChatOpenerId): string =>
    id === "terminal"
      ? t("new_chat_open_terminal")
      : id === "file"
        ? t("new_chat_open_file")
        : t("new_chat_open_editor", { app: editorApp?.name ?? "" });
  const agentLabel = (item: NewChatAgentItem): string =>
    item.label ?? t("new_chat_default_agent");

  const visibleOpeners = openers.filter((id) => matchesNewChatFilter(query, openerLabel(id)));
  const visibleAgents = agents.filter((a) =>
    matchesNewChatFilter(query, agentLabel(a), a.modelLabel),
  );
  const visiblePins = pins.filter((p) => matchesNewChatFilter(query, p.display_name, p.prompt));
  const showSettings = matchesNewChatFilter(query, t("new_chat_agent_settings"));

  // Pinned prompts and the default model label are loaded elsewhere too;
  // refresh here so the menu is right even before a composer has mounted.
  const loadGlobals = useAppStore((s) => s.loadGlobalPinnedPrompts);
  const loadRepo = useAppStore((s) => s.loadRepoPinnedPrompts);
  useEffect(() => {
    loadGlobals().catch((e) => console.error("Failed to load global pinned prompts:", e));
    if (repoId) {
      loadRepo(repoId).catch((e) => console.error("Failed to load repo pinned prompts:", e));
    }
  }, [loadGlobals, loadRepo, repoId]);

  // Anchor under the "+" button, clamped to the viewport.
  useLayoutEffect(() => {
    const anchor = anchorRef.current;
    if (!anchor) return;
    const rect = anchor.getBoundingClientRect();
    const fixed = viewportToFixed(rect.left, rect.bottom + 4);
    const { width: vw, height: vh } = viewportLayoutSize();
    const height = menuRef.current?.offsetHeight ?? 0;
    setPosition(clampMenuToViewport(fixed.x, fixed.y, MENU_WIDTH, height, vw, vh));
  }, [anchorRef]);

  // MenuSurface (a child, so its effects run first) remembers the "+"
  // button as the opener and focuses the first item; the filter then takes
  // focus so typing narrows the list straight away.
  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  // Outside click closes the menu (Escape is handled by MenuSurface).
  useEffect(() => {
    const onDown = (e: MouseEvent) => {
      const target = e.target as Node | null;
      if (!target) return;
      if (menuRef.current?.contains(target)) return;
      if (anchorRef.current?.contains(target)) return;
      onClose();
    };
    window.addEventListener("mousedown", onDown, true);
    return () => window.removeEventListener("mousedown", onDown, true);
  }, [anchorRef, onClose]);

  const runOpener = (id: NewChatOpenerId) => {
    onClose();
    const store = useAppStore.getState();
    if (id === "terminal") {
      // A new shell tab in the strip, selected.
      void openNewTerminalTab(workspaceId);
    } else if (id === "file") {
      store.openCommandPaletteFileMode();
    } else if (editorApp && worktreePath) {
      openWorkspaceInApp(editorApp.id, worktreePath).catch((err) => {
        console.error(`Failed to open workspace in ${editorApp.name}:`, err);
        store.addToast(t("workspace_actions_open_failed", { app: editorApp.name }));
      });
    }
  };

  const runAgent = (item: NewChatAgentItem) => {
    onClose();
    onNewChat(item.model);
  };

  const runPin = (pin: PinnedPrompt) => {
    onClose();
    launchPinnedPromptInNewSession(pin, workspaceId).catch((err) => {
      console.error("[pinned-prompt] Failed to open the chat:", err);
      useAppStore
        .getState()
        .addToast(t("pinned_prompt_launch_failed", { name: pin.display_name }));
    });
  };

  const openAgentSettings = () => {
    onClose();
    useAppStore.getState().openSettings("models");
  };

  // Enter in the filter runs the first visible row; with no filter that is
  // the default agent, so "+ then Enter" still starts a plain new chat.
  const runFirstVisible = () => {
    if (visibleAgents[0]) return runAgent(visibleAgents[0]);
    if (visiblePins[0]) return runPin(visiblePins[0]);
    if (visibleOpeners[0]) return runOpener(visibleOpeners[0]);
    if (showSettings) openAgentSettings();
  };

  const onInputKeyDown = (e: ReactKeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter") {
      e.preventDefault();
      runFirstVisible();
      return;
    }
    // Home / End / left / right edit the text; only up / down move into
    // the menu (handled by MenuSurface's roving focus).
    if (e.key === "Home" || e.key === "End" || e.key === "ArrowLeft" || e.key === "ArrowRight") {
      e.stopPropagation();
    }
  };

  const shortcut = getHotkeyLabel("global.new-tab", keybindings, isMac);
  const pinModelLabel = (pin: PinnedPrompt): string | null => {
    if (!pin.model) return null;
    const resolved = resolvePinnedPromptModel(pin);
    if (!resolved) return null;
    const entry = findModelInRegistry(registry, resolved.model, resolved.provider);
    return entry?.label ?? null;
  };

  const nothing =
    visibleOpeners.length === 0 &&
    visibleAgents.length === 0 &&
    visiblePins.length === 0 &&
    !showSettings;

  return createPortal(
    <MenuSurface
      ref={menuRef}
      aria-label={t("new_chat_menu_aria")}
      className={styles.menu}
      onClose={onClose}
      focusOnOpen
      restoreFocus
      style={{
        left: position?.x ?? 0,
        top: position?.y ?? 0,
        width: MENU_WIDTH,
        visibility: position ? "visible" : "hidden",
      }}
      data-testid="new-chat-menu"
    >
      <div className={styles.filter}>
        <input
          ref={inputRef}
          className={styles.filterInput}
          type="text"
          value={query}
          placeholder={t("new_chat_filter_placeholder")}
          aria-label={t("new_chat_filter_aria")}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={onInputKeyDown}
        />
      </div>
      {visibleOpeners.length > 0 && (
        <div className={styles.openers} role="group" aria-label={t("new_chat_open_group")}>
          {visibleOpeners.map((id) => (
            <button
              key={id}
              type="button"
              role="menuitem"
              tabIndex={-1}
              className={styles.opener}
              onClick={() => runOpener(id)}
            >
              <span className={styles.openerIcon} aria-hidden="true">
                <Icon name={newChatOpenerIconName(id, editorApp?.category ?? null)} />
              </span>
              <span className={styles.openerLabel}>{openerLabel(id)}</span>
            </button>
          ))}
        </div>
      )}
      {visibleAgents.length > 0 && (
        <MenuSection title={t("new_chat_with")} className={styles.section}>
          {visibleAgents.map((item) => (
            <MenuItem
              key={item.key}
              className={styles.agentItem}
              icon={
                <span className={styles.agentMono} aria-hidden="true">
                  {agentLabel(item).slice(0, 2)}
                </span>
              }
              description={
                item.modelLabel || item.isDefault ? (
                  <span className={styles.agentModel}>
                    {[item.modelLabel, item.isDefault ? t("new_chat_default_suffix") : null]
                      .filter(Boolean)
                      .join(" · ")}
                  </span>
                ) : undefined
              }
              shortcut={item.isDefault && shortcut ? shortcut : undefined}
              onSelect={() => runAgent(item)}
              data-default={item.isDefault || undefined}
            >
              {agentLabel(item)}
            </MenuItem>
          ))}
        </MenuSection>
      )}
      {visiblePins.length > 0 && (
        <MenuSection title={t("new_chat_from_pinned")} className={styles.section}>
          {visiblePins.map((pin) => {
            const model = pinModelLabel(pin);
            return (
              <MenuItem
                key={pin.id}
                shortcut={model ?? undefined}
                onSelect={() => runPin(pin)}
                title={pin.prompt}
              >
                {pin.display_name}
              </MenuItem>
            );
          })}
        </MenuSection>
      )}
      {showSettings && (
        <MenuSection className={styles.section}>
          <MenuItem icon={<Icon name="adjust" size={14} />} onSelect={openAgentSettings}>
            {t("new_chat_agent_settings")}
          </MenuItem>
        </MenuSection>
      )}
      {nothing && <div className={styles.empty}>{t("new_chat_no_matches")}</div>}
    </MenuSurface>,
    document.body,
  );
}
