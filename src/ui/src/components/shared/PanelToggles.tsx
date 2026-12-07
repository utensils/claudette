import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { getHotkeyLabel, tooltipAttributes } from "../../hotkeys/display";
import styles from "./PanelToggles.module.css";
import { Icon } from "../ui";

const isMac =
  typeof navigator !== "undefined" && navigator.platform.startsWith("Mac");

export function PanelToggles() {
  const { t } = useTranslation();
  const sidebarVisible = useAppStore((s) => s.sidebarVisible);
  const rightSidebarVisible = useAppStore((s) => s.rightSidebarVisible);
  const toggleSidebar = useAppStore((s) => s.toggleSidebar);
  const toggleRightSidebar = useAppStore((s) => s.toggleRightSidebar);
  const metaKeyHeld = useAppStore((s) => s.metaKeyHeld);
  const keybindings = useAppStore((s) => s.keybindings);
  const sidebarShortcut = getHotkeyLabel("global.toggle-sidebar", keybindings, isMac);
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
