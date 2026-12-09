import { useTranslation } from "react-i18next";
import { Button, Icon } from "../../ui";
import { useAppStore } from "../../../stores/useAppStore";
import { useCopyToClipboard } from "../../../hooks/useCopyToClipboard";
import { focusChatPrompt } from "../../../utils/focusTargets";
import type { DocumentSelectionSlotProps } from "../../documents/pane/DocumentPane";
import { askAboutSelection, askTargetSession, selectionMatchesShown } from "./askAboutSelection";
import styles from "./DocRefPill.module.css";

/**
 * "Ask about this" and "Copy" for the text selected in the document pane,
 * rendered in the pane's selection slot (a bar along the bottom of the
 * document: the frame reports no position for a selection).
 *
 * The selection is the frame's validated message, nothing else. One that
 * does not match the document and version on screen shows no bar.
 */
export function DocumentSelectionBar({ selection, shown, dismiss }: DocumentSelectionSlotProps) {
  const { t } = useTranslation("documents");
  const addToast = useAppStore((s) => s.addToast);
  const canAsk = useAppStore((s) => askTargetSession(s) !== null);
  const { state: copyState, copy } = useCopyToClipboard();
  if (!selectionMatchesShown(selection, shown)) return null;

  const ask = () => {
    const result = askAboutSelection(useAppStore.getState(), selection, shown);
    if (result === "added" || result === "duplicate") {
      dismiss();
      focusChatPrompt();
    } else if (result === "full") {
      addToast(t("ask.too_many"));
    }
  };

  return (
    <div className={styles.bar} role="toolbar" aria-label={t("ask.bar_label")}>
      {canAsk && (
        <Button size="sm" variant="secondary" icon={<Icon name="chat" size={14} />} onClick={ask}>
          {t("ask.ask_about_this")}
        </Button>
      )}
      <Button
        size="sm"
        variant="ghost"
        icon={<Icon name={copyState === "copied" ? "check" : "copy"} size={14} />}
        onClick={() => void copy(selection.quote)}
      >
        {copyState === "copied" ? t("ask.copied") : t("ask.copy")}
      </Button>
    </div>
  );
}

/** For `DocumentPane`'s `renderSelectionActions`. */
export function renderDocumentSelectionBar(props: DocumentSelectionSlotProps) {
  return <DocumentSelectionBar {...props} />;
}
