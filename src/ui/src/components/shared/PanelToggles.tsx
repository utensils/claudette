import { useTranslation } from "react-i18next";
import { toggleTerminalView } from "../terminal/terminalTabActions";
import { selectTerminalViewActive } from "../../stores/slices/terminalSlice";
import { useAppStore } from "../../stores/useAppStore";
import { getHotkeyLabel, tooltipAttributes } from "../../hotkeys/display";
import styles from "./PanelToggles.module.css";
import { Icon } from "../ui";

const isMac =
  typeof navigator !== "undefined" && navigator.platform.startsWith("Mac");

export function PanelToggles() {
  const { t } = useTranslation();
  const sidebarVisible = useAppStore((s) => s.sidebarVisible);
  // The terminal toggle switches the main pane between the chat and the
  // workspace's terminal tabs.
  const terminalPanelVisible = useAppStore(selectTerminalViewActive);
  const rightSidebarVisible = useAppStore((s) => s.rightSidebarVisible);
  const toggleSidebar = useAppStore((s) => s.toggleSidebar);
  const toggleRightSidebar = useAppStore((s) => s.toggleRightSidebar);
  const metaKeyHeld = useAppStore((s) => s.metaKeyHeld);
  const keybindings = useAppStore((s) => s.keybindings);
  const sidebarShortcut = getHotkeyLabel("global.toggle-sidebar", keybindings, isMac);
  const terminalShortcut = getHotkeyLabel("global.toggle-terminal-panel", keybindings, isMac);
  const changesShortcut = getHotkeyLabel("global.toggle-right-sidebar", keybindings, isMac);

  return (
    <div className={styles.toggles}>
      <button
        type="button"
        className={`${styles.toggle} ${sidebarVisible ? styles.active : ""}`}
        onClick={toggleSidebar}
        {...tooltipAttributes(t("panel_toggle_sidebar"), "global.toggle-sidebar", keybindings, isMac, "bottom")}
        aria-label={t("panel_toggle_sidebar")}
        aria-pressed={sidebarVisible}
      >
        <Icon name="sidebar" />
        {sidebarShortcut && (
          <kbd aria-hidden="true" className={`shortcut-badge ${metaKeyHeld ? "shortcut-badge-visible" : ""}`}>{sidebarShortcut}</kbd>
        )}
      </button>
      <button
        type="button"
        className={`${styles.toggle} ${terminalPanelVisible ? styles.active : ""}`}
        onClick={() => void toggleTerminalView()}
        {...tooltipAttributes(t("panel_toggle_terminal"), "global.toggle-terminal-panel", keybindings, isMac, "bottom")}
        aria-label={t("panel_toggle_terminal")}
        aria-pressed={terminalPanelVisible}
      >
        <Icon name="terminal-panel" />
        {terminalShortcut && (
          <kbd aria-hidden="true" className={`shortcut-badge ${metaKeyHeld ? "shortcut-badge-visible" : ""}`}>{terminalShortcut}</kbd>
        )}
      </button>
      <button
        type="button"
        className={`${styles.toggle} ${rightSidebarVisible ? styles.active : ""}`}
        onClick={toggleRightSidebar}
        {...tooltipAttributes(t("panel_toggle_changes"), "global.toggle-right-sidebar", keybindings, isMac, "bottom")}
        aria-label={t("panel_toggle_changes")}
        aria-pressed={rightSidebarVisible}
      >
        <Icon name="rail" />
        {changesShortcut && (
          <kbd aria-hidden="true" className={`shortcut-badge ${metaKeyHeld ? "shortcut-badge-visible" : ""}`}>{changesShortcut}</kbd>
        )}
      </button>
    </div>
  );
}
