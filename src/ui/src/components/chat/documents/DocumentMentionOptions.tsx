import { useTranslation } from "react-i18next";
import { Icon } from "../../ui";
import type { DocumentSearchHit } from "../../../types/documents";
import pickerStyles from "../FileMentionPicker.module.css";
import { revealInvisible } from "../../../utils/revealInvisible";

/**
 * Documents in the `@` picker, listed after the files so no file option moves.
 * `firstIndex` is the option index of the first document.
 */
export function DocumentMentionOptions({
  hits,
  firstIndex,
  selectedIndex,
  onSelect,
  onHover,
}: {
  hits: readonly DocumentSearchHit[];
  firstIndex: number;
  selectedIndex: number;
  onSelect: (hit: DocumentSearchHit) => void;
  onHover: (index: number) => void;
}) {
  const { t } = useTranslation("documents");
  return (
    <>
      {hits.map((hit, i) => {
        const index = firstIndex + i;
        const selected = index === selectedIndex;
        return (
          <div
            key={`__document__${hit.document.id}`}
            role="option"
            aria-selected={selected}
            className={`${pickerStyles.item} ${selected ? pickerStyles.itemSelected : ""}`}
            onClick={() => onSelect(hit)}
            onMouseEnter={() => onHover(index)}
            data-testid="document-mention-option"
          >
            <span className={pickerStyles.atSign} aria-hidden="true">
              <Icon name="docs" size={14} />
            </span>
            <bdi className={pickerStyles.pathText}>
              {hit.document.title.trim() === "" ? t("ask.untitled") : revealInvisible(hit.document.title)}
            </bdi>
            <span className={pickerStyles.dirBadge}>
              {t("ask.mention_badge", { version: hit.document.current_version })}
            </span>
          </div>
        );
      })}
    </>
  );
}
