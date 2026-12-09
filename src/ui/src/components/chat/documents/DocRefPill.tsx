import { useTranslation } from "react-i18next";
import { Icon } from "../../ui";
import { revealInvisible, truncateForDisplay, type DocRef } from "./docRefBlock";
import styles from "./DocRefPill.module.css";

/** Characters of the quote shown in a pill; the full quote is the tooltip. */
const QUOTE_DISPLAY = 80;
const TITLE_DISPLAY = 48;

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

/** A row of pills; renders nothing without references. */
export function DocRefPillList({
  refs,
  className,
  onRemove,
  onOpen,
}: {
  refs: readonly (DocRef & { key?: string })[];
  className?: string;
  onRemove?: (index: number) => void;
  onOpen?: (ref: DocRef) => void;
}) {
  const { t } = useTranslation("documents");
  if (refs.length === 0) return null;
  return (
    <div className={`${styles.list} ${className ?? ""}`} role="list" aria-label={t("ask.pills_label")}>
      {refs.map((ref, i) => (
        <DocRefPill
          key={ref.key ?? i}
          docRef={ref}
          onRemove={onRemove ? () => onRemove(i) : undefined}
          onOpen={onOpen ? () => onOpen(ref) : undefined}
        />
      ))}
    </div>
  );
}

/** A compact "N document references" chip, where pills do not fit. */
export function DocRefCountChip({ count }: { count: number }) {
  const { t } = useTranslation("documents");
  if (count === 0) return null;
  return (
    <span className={styles.countChip} data-testid="doc-ref-count">
      <Icon name="docs" size={14} />
      {t("ask.refs_count", { count })}
    </span>
  );
}
