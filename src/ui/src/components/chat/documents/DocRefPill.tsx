import { useTranslation } from "react-i18next";
import { Icon } from "../../ui";
import { revealInvisible } from "../../../utils/revealInvisible";
import { truncateForDisplay, type DocRef } from "./docRefBlock";
import { isChoiceRef, type ChoiceRef, type MessageRef } from "./composerRefs";
import { useDocumentRecord } from "./useDocumentRecord";
import styles from "./DocRefPill.module.css";

/** Characters of the quote shown in a pill; the full quote is the tooltip. */
const QUOTE_DISPLAY = 80;
const CAPTION_DISPLAY = 48;
const TITLE_DISPLAY = 48;
/** The document title in a choice pill, after the option and caption. */
const CHOICE_DOC_DISPLAY = 32;

/**
 * One document reference: title, version and, for "Ask about this", the
 * quote. Every value is untrusted and rendered only as React text, never as
 * markup.
 */
export function DocRefPill({
  docRef,
  onRemove,
  onOpen,
}: {
  docRef: DocRef;
  onRemove?: () => void;
  onOpen?: () => void;
}) {
  const { t } = useTranslation("documents");
  // Shown text only: invisible and bidi controls appear as ⟨U+XXXX⟩.
  const title = docRef.title.trim() === "" ? t("ask.untitled") : revealInvisible(docRef.title);
  const quote = docRef.quote === null ? null : revealInvisible(docRef.quote);
  const tooltip =
    quote === null
      ? t("ask.pill_mention_title", { title, version: docRef.version })
      : t("ask.pill_quote_title", { title, version: docRef.version, quote });
  const label = (
    <>
      <span className={styles.icon} aria-hidden="true">
        <Icon name="docs" size={14} />
      </span>
      <bdi className={styles.title}>{truncateForDisplay(title, TITLE_DISPLAY)}</bdi>
      <span className={styles.version}>{t("ask.pill_version", { version: docRef.version })}</span>
      {quote !== null && (
        <bdi className={styles.quote}>
          {t("ask.pill_quote", { quote: truncateForDisplay(quote, QUOTE_DISPLAY) })}
        </bdi>
      )}
    </>
  );
  return (
    <span className={styles.pill} role="listitem" title={tooltip} data-testid="doc-ref-pill">
      {onOpen ? (
        <button type="button" className={styles.open} onClick={onOpen}>
          {label}
        </button>
      ) : (
        <span className={styles.open}>{label}</span>
      )}
      {onRemove && (
        <button
          type="button"
          className={styles.remove}
          onClick={onRemove}
          aria-label={t("ask.pill_remove", { title })}
          title={t("ask.pill_remove", { title })}
        >
          <Icon name="close" size={14} />
        </button>
      )}
    </span>
  );
}

/**
 * One picked option of a choice block: "Choose B · Catch up once from
 * "Missed runs"", then, for a block in a document, the document's title and
 * the version that was shown. Every value is untrusted and rendered only as
 * React text.
 */
export function ChoiceRefPill({
  choice,
  onRemove,
  onOpen,
}: {
  choice: ChoiceRef;
  onRemove?: () => void;
  onOpen?: () => void;
}) {
  const { t } = useTranslation("documents");
  const option = `${revealInvisible(choice.optionId)} · ${revealInvisible(choice.optionName)}`;
  const caption = revealInvisible(choice.caption);
  const docTitle = useChoiceDocumentTitle(choice.documentId);
  const full =
    choice.documentId === null || choice.version === null
      ? t("ask.choice_title", { option, caption })
      : t("ask.choice_title_in_document", { option, caption, title: docTitle, version: choice.version });
  const label = (
    <>
      <span className={styles.icon} aria-hidden="true">
        <Icon name="reply-into" size={14} />
      </span>
      <span className={styles.choiceText}>
        {t("ask.choice_prefix")} <bdi className={styles.title}>{truncateForDisplay(option, TITLE_DISPLAY)}</bdi>{" "}
        <bdi>{t("ask.choice_from", { caption: truncateForDisplay(caption, CAPTION_DISPLAY) })}</bdi>
      </span>
      {choice.version !== null && (
        <span className={styles.choiceDoc}>
          <bdi className={styles.choiceDocTitle}>{truncateForDisplay(docTitle, CHOICE_DOC_DISPLAY)}</bdi>
          <span className={styles.version}>{t("ask.pill_version", { version: choice.version })}</span>
        </span>
      )}
    </>
  );
  return (
    <span className={styles.pill} role="listitem" title={full} data-testid="choice-ref-pill">
      {onOpen ? (
        // Named by the full text: the shortened parts sit in separate flex
        // items, which do not read as one sentence.
        <button type="button" className={styles.open} onClick={onOpen} aria-label={full}>
          {label}
        </button>
      ) : (
        <span className={styles.open}>{label}</span>
      )}
      {onRemove && (
        <button
          type="button"
          className={styles.remove}
          onClick={onRemove}
          aria-label={t("ask.pill_remove", { title: full })}
          title={t("ask.pill_remove", { title: full })}
        >
          <Icon name="close" size={14} />
        </button>
      )}
    </span>
  );
}

/** The title of the document a choice came from, for display; a short word
 *  while it loads or when it cannot be read. */
function useChoiceDocumentTitle(documentId: string | null): string {
  const { t } = useTranslation("documents");
  const lookup = useDocumentRecord(documentId);
  // A record can be absent even when "found" (a mocked or empty reply).
  const title = lookup.state === "found" ? (lookup.record as { title?: unknown } | null)?.title : undefined;
  return typeof title === "string" && title.trim() !== "" ? revealInvisible(title) : t("ask.choice_document");
}

/** A row of pills; renders nothing without references. */
export function DocRefPillList({
  refs,
  className,
  onRemove,
  onOpen,
}: {
  refs: readonly (MessageRef & { key?: string })[];
  className?: string;
  onRemove?: (index: number) => void;
  onOpen?: (ref: MessageRef) => void;
}) {
  const { t } = useTranslation("documents");
  if (refs.length === 0) return null;
  return (
    <div
      className={`${styles.list} ${className ?? ""}`}
      role="list"
      aria-label={t(refs.some(isChoiceRef) ? "ask.pills_label_mixed" : "ask.pills_label")}
    >
      {refs.map((ref, i) =>
        isChoiceRef(ref) ? (
          <ChoiceRefPill
            key={ref.key ?? i}
            choice={ref}
            onRemove={onRemove ? () => onRemove(i) : undefined}
            // A choice opens its document only when it came from one.
            onOpen={onOpen && ref.documentId !== null ? () => onOpen(ref) : undefined}
          />
        ) : (
          <DocRefPill
            key={ref.key ?? i}
            docRef={ref}
            onRemove={onRemove ? () => onRemove(i) : undefined}
            onOpen={onOpen ? () => onOpen(ref) : undefined}
          />
        ),
      )}
    </div>
  );
}

/** A compact "N document references" chip, where pills do not fit. */
export function DocRefCountChip({ count, choices = 0 }: { count: number; choices?: number }) {
  const { t } = useTranslation("documents");
  if (count === 0) return null;
  return (
    <span className={styles.countChip} data-testid="doc-ref-count">
      <Icon name="docs" size={14} />
      {t(choices > 0 ? "ask.refs_count_mixed" : "ask.refs_count", { count })}
    </span>
  );
}
