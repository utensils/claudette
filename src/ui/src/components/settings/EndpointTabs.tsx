import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { Icon, nextRovingIndex } from "../ui";
import { cx } from "../ui/cx";
import { EditableBackendName } from "./EditableBackendName";
import {
  scrollEdges,
  scrollLeftToReveal,
  wheelScrollDelta,
  type ScrollEdges,
} from "./endpointTabScroll";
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

const NO_EDGES: ScrollEdges = { left: false, right: false };

/**
 * The tab strip of the API endpoints card: one tab per endpoint, and a plus
 * that starts a new one. Each tab carries a dot showing whether that
 * endpoint is switched on, so the state of all of them is visible without
 * opening each. The selected tab is also where its endpoint is renamed:
 * clicking the name again edits it in place. While a new endpoint is being
 * entered it has a tab of its own at the end.
 *
 * With more endpoints than fit, the tabs scroll sideways. That is made
 * visible and easy: the cut-off edge fades and gets an arrow button, an
 * ordinary mouse wheel scrolls the strip, the selected tab is always
 * brought into view, and the plus stays put outside the scrolling part.
 */
export function EndpointTabs({
  tabs,
  selectedId,
  adding,
  canAdd,
  rename,
  scrollMemory,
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
  /**
   * Where the strip's scroll position is kept by whoever owns the card. The
   * strip is rebuilt whenever a different endpoint is shown, and without
   * this it would jump back to the first tab on every click.
   */
  scrollMemory?: { current: number };
  onSelect: (id: string) => void;
  onAdd: () => void;
}) {
  const { t } = useTranslation("settings");
  const scroller = useRef<HTMLDivElement>(null);
  const refs = useRef(new Map<string, HTMLElement>());
  const newTab = useRef<HTMLSpanElement>(null);
  const [edges, setEdges] = useState<ScrollEdges>(NO_EDGES);

  const measure = () => {
    const element = scroller.current;
    if (!element) return;
    if (scrollMemory) scrollMemory.current = element.scrollLeft;
    const next = scrollEdges(element);
    setEdges((current) =>
      current.left === next.left && current.right === next.right ? current : next,
    );
  };

  // Restore where the strip was, then make sure the tab in use is visible.
  // Runs before paint so neither step is seen as a jump.
  const selectedKey = adding ? "__new__" : selectedId;
  useLayoutEffect(() => {
    const element = scroller.current;
    if (!element) return;
    if (scrollMemory) element.scrollLeft = scrollMemory.current;
    const current = adding ? newTab.current : refs.current.get(selectedId);
    if (current) element.scrollLeft = scrollLeftToReveal(element, current);
    measure();
    // `measure` and the refs are stable for the life of the strip.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectedKey, tabs.length]);

  useEffect(() => {
    const element = scroller.current;
    if (!element) return;
    // A plain mouse wheel only scrolls vertically; turn it sideways here so
    // the strip does not need a trackpad or a tilting wheel. Registered by
    // hand because React's wheel listeners are passive and cannot stop the
    // page from scrolling along.
    const onWheel = (event: WheelEvent) => {
      const delta = wheelScrollDelta(event, scrollEdges(element));
      if (delta === 0) return;
      event.preventDefault();
      element.scrollLeft += delta;
    };
    element.addEventListener("wheel", onWheel, { passive: false });
    const observer =
      typeof ResizeObserver === "undefined" ? null : new ResizeObserver(() => measure());
    observer?.observe(element);
    return () => {
      element.removeEventListener("wheel", onWheel);
      observer?.disconnect();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const page = (direction: -1 | 1) => {
    const element = scroller.current;
    if (!element) return;
    element.scrollBy({ left: direction * element.clientWidth * 0.7, behavior: "smooth" });
  };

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
    <div className={styles.strip}>
      <div className={styles.scrollWrap}>
        {edges.left && (
          <button
            type="button"
            tabIndex={-1}
            className={cx(styles.scrollBtn, styles.scrollBtnLeft)}
            aria-label={t("models_endpoint_tabs_scroll_left")}
            title={t("models_endpoint_tabs_scroll_left")}
            onClick={() => page(-1)}
          >
            <Icon name="chevron-left" size={14} />
          </button>
        )}
        <div
          ref={scroller}
          className={cx(
            styles.tabs,
            edges.left && styles.fadeLeft,
            edges.right && styles.fadeRight,
          )}
          role="tablist"
          aria-label={t("models_backend_api_endpoints")}
          onScroll={measure}
        >
          {tabs.map((tab, index) => {
            const selected = !adding && tab.id === selectedId;
            const setRef = (element: HTMLElement | null) => {
              if (element) refs.current.set(tab.id, element);
              else refs.current.delete(tab.id);
            };
            const onKeyDown = (e: KeyboardEvent) => {
              // Left to the rename input while a name is being typed.
              if (e.target instanceof HTMLInputElement) return;
              if (move(index, e.key)) e.preventDefault();
            };
            const dot = <span className={cx(styles.dot, tab.enabled && styles.dotOn)} aria-hidden />;
            if (selected && rename) {
              return (
                <div
                  key={tab.id}
                  ref={setRef}
                  role="tab"
                  aria-selected
                  className={cx(styles.tab, styles.tabSelected)}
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
                ref={setRef}
                type="button"
                role="tab"
                aria-selected={selected}
                tabIndex={selected || (adding && index === 0) ? 0 : -1}
                className={cx(styles.tab, selected && styles.tabSelected)}
                title={tab.display}
                onClick={() => onSelect(tab.id)}
                onKeyDown={onKeyDown}
              >
                {dot}
                <span className={styles.tabLabel}>{tab.display}</span>
              </button>
            );
          })}
          {adding && (
            <span
              ref={newTab}
              className={cx(styles.tab, styles.tabSelected, styles.tabNew)}
              aria-current="true"
            >
              <span className={styles.tabLabel}>{t("models_endpoint_new_tab")}</span>
            </span>
          )}
        </div>
        {edges.right && (
          <button
            type="button"
            tabIndex={-1}
            className={cx(styles.scrollBtn, styles.scrollBtnRight)}
            aria-label={t("models_endpoint_tabs_scroll_right")}
            title={t("models_endpoint_tabs_scroll_right")}
            onClick={() => page(1)}
          >
            <Icon name="chevron-right" size={14} />
          </button>
        )}
      </div>
      {canAdd && !adding && (
        <button
          type="button"
          className={styles.add}
          aria-label={t("models_endpoint_add_button")}
          title={t("models_endpoint_add_button")}
          onClick={onAdd}
        >
          <Icon name="add" size={14} />
        </button>
      )}
    </div>
  );
}
