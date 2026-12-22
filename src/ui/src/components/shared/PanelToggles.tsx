import { createContext, useContext, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { getHotkeyLabel, tooltipAttributes } from "../../hotkeys/display";
import type { HotkeyActionId } from "../../hotkeys/actions";
import styles from "./PanelToggles.module.css";
import { Icon, type IconName } from "../ui";

const isMac =
  typeof navigator !== "undefined" && navigator.platform.startsWith("Mac");

/** On macOS the left sidebar toggle lives in the title-bar strip beside the
 *  traffic lights (`TitleBarSidebarToggle`), so it stays put whether the
 *  sidebar is open or closed. Elsewhere there are no traffic lights and the
 *  toggle leads the panel header instead. */
export const SIDEBAR_TOGGLE_IN_TITLE_BAR = isMac;

interface PanelToggleButtonProps {
  label: string;
  hotkey: HotkeyActionId;
  icon: IconName;
  pressed: boolean;
  onToggle: () => void;
  className?: string;
}

function PanelToggleButton({
  label,
  hotkey,
  icon,
  pressed,
  onToggle,
  className,
}: PanelToggleButtonProps) {
  const metaKeyHeld = useAppStore((s) => s.metaKeyHeld);
  const keybindings = useAppStore((s) => s.keybindings);
  const shortcut = getHotkeyLabel(hotkey, keybindings, isMac);

  return (
    <button
      type="button"
      className={`${styles.toggle} ${pressed ? styles.active : ""} ${className ?? ""}`}
      onClick={onToggle}
      {...tooltipAttributes(label, hotkey, keybindings, isMac, "bottom")}
      aria-label={label}
      aria-pressed={pressed}
    >
      <Icon name={icon} />
      {shortcut && (
        <kbd aria-hidden="true" className={`shortcut-badge ${metaKeyHeld ? "shortcut-badge-visible" : ""}`}>{shortcut}</kbd>
      )}
    </button>
  );
}

/** Toggle for the left (workspaces) sidebar. */
export function SidebarToggle({ className }: { className?: string }) {
  const { t } = useTranslation();
  const sidebarVisible = useAppStore((s) => s.sidebarVisible);
  const toggleSidebar = useAppStore((s) => s.toggleSidebar);
  return (
    <PanelToggleButton
      label={t("panel_toggle_sidebar")}
      hotkey="global.toggle-sidebar"
      icon="sidebar"
      pressed={sidebarVisible}
      onToggle={toggleSidebar}
      className={className}
    />
  );
}

/** macOS only: the left sidebar toggle pinned just right of the traffic
 *  lights, above both the sidebar and the panel header. */
export function TitleBarSidebarToggle() {
  if (!SIDEBAR_TOGGLE_IN_TITLE_BAR) return null;
  return <SidebarToggle className={styles.titleBar} />;
}

/** Toggle for the right (changes) sidebar; sits at the far right of the
 *  panel header. */
export function RightSidebarToggle() {
  const { t } = useTranslation();
  const rightSidebarVisible = useAppStore((s) => s.rightSidebarVisible);
  const toggleRightSidebar = useAppStore((s) => s.toggleRightSidebar);
  return (
    <PanelToggleButton
      label={t("panel_toggle_changes")}
      hotkey="global.toggle-right-sidebar"
      icon="rail"
      pressed={rightSidebarVisible}
      onToggle={toggleRightSidebar}
    />
  );
}

/** Provided with `true` by an outer frame (e.g. `FactoryWorkspaceFrame`) when
 *  its own header already renders `RightSidebarToggle`, so nested headers
 *  (`WorkspacePanelHeader` inside the lead chat tab) don't render a duplicate. */
const OuterRightSidebarToggleContext = createContext(false);

export function RightSidebarToggleHost({
  owned,
  children,
}: {
  owned: boolean;
  children: ReactNode;
}) {
  return (
    <OuterRightSidebarToggleContext.Provider value={owned}>
      {children}
    </OuterRightSidebarToggleContext.Provider>
  );
}

export function useOuterOwnsRightSidebarToggle(): boolean {
  return useContext(OuterRightSidebarToggleContext);
}
