import { useId, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { nextRovingIndex } from "../ui";
import styles from "./ProjectPage.module.css";

export interface ProjectTab {
  id: string;
  label: string;
  /** Badge next to the label; omit while unknown. */
  count?: string;
  panel: ReactNode;
}

/** The project page's tablist. Adding a tab is adding an entry to `tabs`;
 *  only the selected panel is mounted, so a hidden list never polls. */
export function ProjectTabs({ tabs, label }: { tabs: readonly ProjectTab[]; label: string }) {
  const [selectedId, setSelectedId] = useState(tabs[0]?.id);
  const selected = tabs.find((tab) => tab.id === selectedId) ?? tabs[0];
  const refs = useRef(new Map<string, HTMLButtonElement>());
  const baseId = useId();

  const onKeyDown = (event: KeyboardEvent) => {
    const next = nextRovingIndex(
      event.key,
      tabs.indexOf(selected),
      tabs.map(() => false),
      "horizontal",
    );
    if (next === null) return;
    event.preventDefault();
    setSelectedId(tabs[next].id);
    refs.current.get(tabs[next].id)?.focus();
  };

  if (!selected) return null;

  return (
    <div className={styles.tabs}>
      <div role="tablist" aria-label={label} className={styles.tabList}>
        {tabs.map((tab) => (
          <button
            key={tab.id}
            ref={(el) => {
              if (el) refs.current.set(tab.id, el);
              else refs.current.delete(tab.id);
            }}
            type="button"
            role="tab"
            id={`${baseId}-tab-${tab.id}`}
            aria-selected={tab === selected}
            aria-controls={`${baseId}-panel`}
            tabIndex={tab === selected ? 0 : -1}
            className={styles.tab}
            onClick={() => setSelectedId(tab.id)}
            onKeyDown={onKeyDown}
          >
            {tab.label}
            {tab.count !== undefined && <span className={styles.tabCount}>{tab.count}</span>}
          </button>
        ))}
      </div>
      <div role="tabpanel" className={styles.tabPanel} id={`${baseId}-panel`} aria-labelledby={`${baseId}-tab-${selected.id}`}>
        {selected.panel}
      </div>
    </div>
  );
}
