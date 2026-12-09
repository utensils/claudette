import { DocumentThumbnail } from "../../documents/DocumentThumbnail";
import styles from "./DocumentToolCard.module.css";

export interface CardThumbnailProps {
  documentId: string | null;
  version: number | null;
}

/**
 * The published card's thumbnail slot: the shared `DocumentThumbnail` (D29:
 * the sandboxed frame scaled down, loaded lazily, capped and non-interactive),
 * given only the document and version, no handlers. Without both it is a
 * static placeholder. The card itself never mounts an interactive document.
 */
export function CardThumbnail({ documentId, version }: CardThumbnailProps) {
  if (documentId && version) {
    return (
      <div
        className={styles.thumbnailSlot}
        data-testid="document-card-thumbnail"
        data-document-id={documentId}
        data-version={version}
      >
        <DocumentThumbnail documentId={documentId} version={version} />
      </div>
    );
  }
  return (
    <div className={styles.thumbnail} aria-hidden="true" data-testid="document-card-thumbnail">
      <span className={styles.thumbTitle} />
      <span className={styles.thumbLine} />
      <span className={styles.thumbLineShort} />
      <span className={styles.thumbBlock} />
    </div>
  );
}
