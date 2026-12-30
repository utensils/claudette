import { useEffect, useRef, type KeyboardEvent, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { DocumentReviewTab } from "../../../stores/slices/documentsSlice";
import { Icon, nextRovingIndex } from "../../ui";
import styles from "./ReviewPanel.module.css";

const TABS: readonly DocumentReviewTab[] = ["history", "details"];

export interface ReviewPanelProps {
  id: string;
  tab: DocumentReviewTab;
  onTabChange: (tab: DocumentReviewTab) => void;
  /** Close, and put focus back on the header button. */
  onClose: () => void;
  /** Only the selected tab is mounted. */
  children: ReactNode;
}

/** The review view's side panel: History and Details. Opening it moves focus
 *  into it; Escape inside it closes it. */
export function ReviewPanel({ id, tab, onTabChange, onClose, children }: ReviewPanelProps) {
  const { t } = useTranslation("documents");
  const panelRef = useRef<HTMLElement>(null);
  const tabRefs = useRef(new Map<DocumentReviewTab, HTMLButtonElement>());
  const label = (which: DocumentReviewTab) =>
    which === "history" ? t("review.history") : t("review.details");

  // On open only, never on a tab change (focus is on the tab then): the
  // selected version in History, the tab itself in Details.
  const openedOn = useRef(tab);
  useEffect(() => {
    const version = panelRef.current?.querySelector<HTMLElement>('[role="option"][tabindex="0"]');
    (version ?? tabRefs.current.get(openedOn.current))?.focus({ preventScroll: version === null });
  }, []);

  const onKeyDown = (e: KeyboardEvent<HTMLElement>) => {
    if (e.key !== "Escape" || e.defaultPrevented) return;
    e.preventDefault();
    // The app's own Escape would stop a running agent.
    e.stopPropagation();
    onClose();
  };

  const onTabKeyDown = (e: KeyboardEvent<HTMLButtonElement>) => {
    const next = nextRovingIndex(e.key, TABS.indexOf(tab), TABS.map(() => false), "horizontal");
    if (next === null) return;
    e.preventDefault();
    onTabChange(TABS[next]);
    tabRefs.current.get(TABS[next])?.focus();
  };

  return (
    <aside
      ref={panelRef}
      id={id}
      className={styles.panel}
      // A click on plain text or, in WebKit, on a button focuses the nearest
      // focusable ancestor. That must be the panel, or Escape would miss it.
      tabIndex={-1}
      aria-label={t("review.panel_label")}
      data-testid="review-panel"
      onKeyDown={onKeyDown}
    >
      <div className={styles.bar}>
        <div role="tablist" aria-label={t("review.panel_label")} className={styles.tabs}>
          {TABS.map((which) => (
            <button
              key={which}
              ref={(el) => {
                if (el) tabRefs.current.set(which, el);
                else tabRefs.current.delete(which);
              }}
              type="button"
              role="tab"
              id={`${id}-tab-${which}`}
              aria-selected={which === tab}
              aria-controls={`${id}-content`}
              tabIndex={which === tab ? 0 : -1}
              className={styles.tab}
              onClick={(e) => {
                // WebKit does not focus a clicked button.
                e.currentTarget.focus();
                onTabChange(which);
              }}
              onKeyDown={onTabKeyDown}
            >
              {label(which)}
            </button>
          ))}
        </div>
        <button
          type="button"
          className={styles.close}
          aria-label={t("review.panel_close")}
          title={t("review.panel_close")}
          onClick={onClose}
        >
          <Icon name="close" />
        </button>
      </div>
      <div
        role="tabpanel"
        id={`${id}-content`}
        aria-labelledby={`${id}-tab-${tab}`}
        className={styles.content}
      >
        {children}
      </div>
    </aside>
  );
}
