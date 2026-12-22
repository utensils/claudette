import { useState, type ReactNode } from "react";
import { LoadingLabelView } from "../ui/LoadingLabelView";
import { RichBlockError, RichBlockFrame } from "./RichBlockFrame";
import { useBlockHost } from "./host";
import { useHostLoad } from "./useHostLoad";
import type { AnnotateSpec } from "./types";
import styles from "./AnnotateBlock.module.css";

/** A screenshot with numbered pins placed in percent; the notes are listed
 *  below the image at every width so nothing depends on pin position. */
export function AnnotateBlock({ spec, fallback }: { spec: AnnotateSpec; fallback: ReactNode }) {
  const { t, readImage } = useBlockHost();
  const image = useHostLoad(spec.image, () => readImage(spec.image), [spec.image, readImage]);
  // A file that is not a decodable image would otherwise draw an empty box.
  const [undrawable, setUndrawable] = useState<string | null>(null);
  if (undrawable !== null && undrawable === spec.image && image.status === "ready") {
    return (
      <RichBlockError
        kind="annotate"
        error={t("rich_block_image_failed", { path: spec.image })}
        fallback={fallback}
      />
    );
  }
  if (image.status === "error") {
    return <RichBlockError kind="annotate" error={image.error} fallback={fallback} />;
  }
  return (
    <RichBlockFrame
      kind="annotate"
      caption={t("rich_block_caption_annotate")}
      fallback={fallback}
      copyText={() => spec.pins.map((p, i) => `${i + 1}. ${p.text}`).join("\n")}
    >
      {image.status === "loading" ? (
        <LoadingLabelView label={t("rich_block_loading_source", { path: spec.image })} />
      ) : (
        <>
          <div className={styles.stage}>
            <img
              className={styles.image}
              src={image.value}
              alt={spec.alt ?? ""}
              onError={() => setUndrawable(spec.image)}
            />
            {spec.pins.map((p, i) => (
              <span
                key={i}
                className={styles.pin}
                aria-hidden="true"
                data-pin={i + 1}
                style={{ left: `${p.x}%`, top: `${p.y}%` }}
              >
                {i + 1}
              </span>
            ))}
          </div>
          {spec.alt && <p className={styles.alt}>{spec.alt}</p>}
          <ol className={styles.notes}>
            {spec.pins.map((p, i) => (
              <li key={i} className={styles.note} value={i + 1}>
                <span className={styles.num} aria-hidden="true">
                  {i + 1}
                </span>
                <span>{p.text}</span>
              </li>
            ))}
          </ol>
        </>
      )}
    </RichBlockFrame>
  );
}
