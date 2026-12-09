import styles from "./DocumentToolCard.module.css";

export interface CardThumbnailProps {
  documentId: string | null;
  version: number | null;
}

/**
 * The published card's thumbnail slot. A static placeholder for now: the
 * shared `DocumentThumbnail` (issue 1098, D29: the sandboxed frame scaled down
 * and loaded lazily) replaces this body, keeping the props. The card itself
 * never mounts a document.
 */
export function CardThumbnail({ documentId, version }: CardThumbnailProps) {
  return (
    <div
      className={styles.thumbnail}
      aria-hidden="true"
      data-testid="document-card-thumbnail"
      data-document-id={documentId ?? undefined}
      data-version={version ?? undefined}
    >
      <span className={styles.thumbTitle} />
      <span className={styles.thumbLine} />
      <span className={styles.thumbLineShort} />
      <span className={styles.thumbBlock} />
    </div>
  );
}
