import { useRef } from "react";
import { useTranslation } from "react-i18next";
import { Icon, nextRovingIndex } from "../ui";
import { EditableBackendName } from "./EditableBackendName";
import styles from "./EndpointTabs.module.css";

export interface EndpointTab {
  id: string;
  /** The endpoint's own name: what renaming edits. */
  label: string;
  /** The name as shown, numbered when another endpoint shares it. */
  display: string;
  enabled: boolean;
}

/** Lets the selected tab rename its endpoint, with the name to fall back to. */
export interface EndpointRename {
  fallback: string;
  onRename: (name: string) => void;
}

/**
 * The tab strip of the API endpoints card: one tab per endpoint, and a plus
 * that starts a new one. Each tab carries a dot showing whether that
 * endpoint is switched on, so the state of all of them is visible without
 * opening each. The selected tab is also where its endpoint is renamed:
 * clicking the name again edits it in place. While a new endpoint is being
 * entered it has a tab of its own at the end, in place of the plus.
 */
export function EndpointTabs({
  tabs,
  selectedId,
  adding,
  canAdd,
  rename,
  onSelect,
  onAdd,
}: {
  tabs: readonly EndpointTab[];
  selectedId: string;
  /** A new endpoint is being entered; its provisional tab is the selected one. */
  adding: boolean;
  canAdd: boolean;
  /** Present when the selected endpoint can be renamed from its tab. */
  rename?: EndpointRename;
  onSelect: (id: string) => void;
  onAdd: () => void;
}) {
  const { t } = useTranslation("settings");
  const refs = useRef(new Map<string, HTMLElement>());

  // Arrow keys (and Home / End) move between tabs and select as they go,
  // the tablist pattern for tabs whose panels are cheap to show.
  const move = (from: number, key: string): boolean => {
    const index = nextRovingIndex(key, from, tabs.map(() => false), "horizontal");
    const next = index === null ? undefined : tabs[index];
    if (!next) return false;
    onSelect(next.id);
    const element = refs.current.get(next.id);
    // The selected tab is a wrapper around its rename control.
    (element?.querySelector("button") ?? element)?.focus();
    return true;
  };

  return (
    <div className={styles.tabs} role="tablist" aria-label={t("models_backend_api_endpoints")}>
      {tabs.map((tab, index) => {
        const selected = !adding && tab.id === selectedId;
        const onKeyDown = (e: React.KeyboardEvent) => {
          // Left to the rename input while a name is being typed.
          if (e.target instanceof HTMLInputElement) return;
          if (move(index, e.key)) e.preventDefault();
        };
        const dot = (
          <span className={`${styles.dot}${tab.enabled ? ` ${styles.dotOn}` : ""}`} aria-hidden />
        );
        if (selected && rename) {
          return (
            <div
              key={tab.id}
              ref={(element) => {
                if (element) refs.current.set(tab.id, element);
                else refs.current.delete(tab.id);
              }}
              role="tab"
              aria-selected
              className={`${styles.tab} ${styles.tabSelected}`}
              onKeyDown={onKeyDown}
            >
              {dot}
              <EditableBackendName
                className={styles.tabName}
                label={tab.label}
                display={tab.display}
                fallback={rename.fallback}
                onCommit={rename.onRename}
              />
            </div>
          );
        }
        return (
          <button
            key={tab.id}
            ref={(element) => {
              if (element) refs.current.set(tab.id, element);
              else refs.current.delete(tab.id);
            }}
            type="button"
            role="tab"
            aria-selected={selected}
            tabIndex={selected || (adding && index === 0) ? 0 : -1}
            className={`${styles.tab}${selected ? ` ${styles.tabSelected}` : ""}`}
            title={tab.display}
            onClick={() => onSelect(tab.id)}
            onKeyDown={onKeyDown}
          >
            {dot}
            <span className={styles.tabLabel}>{tab.display}</span>
          </button>
        );
      })}
      {adding ? (
        <span className={`${styles.tab} ${styles.tabSelected} ${styles.tabNew}`} aria-current="true">
          <span className={styles.tabLabel}>{t("models_endpoint_new_tab")}</span>
        </span>
      ) : (
        canAdd && (
          <button
            type="button"
            className={styles.add}
            aria-label={t("models_endpoint_add_button")}
            title={t("models_endpoint_add_button")}
            onClick={onAdd}
          >
            <Icon name="add" size={14} />
          </button>
        )
      )}
    </div>
  );
}
