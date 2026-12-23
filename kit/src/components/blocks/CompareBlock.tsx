import { useState, type CSSProperties, type ReactNode } from "react";
import { LoadingLabelView } from "../ui/LoadingLabelView";
import { RichBlockError, RichBlockFrame } from "./RichBlockFrame";
import { useBlockHost } from "./host";
import { useHostLoad, type HostLoad } from "./useHostLoad";
import type { CompareSpec } from "./types";
import styles from "./CompareBlock.module.css";

/** Most lines of a text side that are drawn. */
const MAX_TEXT_LINES = 200;

interface Sides {
  before: string;
  after: string;
}

function useSides(spec: CompareSpec): HostLoad<Sides> {
  const { readImage, readTextFile, t } = useBlockHost();
  return useHostLoad<Sides>(
    spec.before,
    async () => {
      if (spec.media === "image") {
        const [before, after] = await Promise.all([readImage(spec.before), readImage(spec.after)]);
        return { before, after };
      }
      const read = async (path: string): Promise<string> => {
        const file = await readTextFile(path);
        if (file.is_binary || file.content === null) throw new Error(t("rich_block_source_binary", { path }));
        return file.content.split("\n").slice(0, MAX_TEXT_LINES).join("\n");
      };
      const [before, after] = await Promise.all([read(spec.before), read(spec.after)]);
      return { before, after };
    },
    [spec.media, spec.before, spec.after, readImage, readTextFile],
  );
}

function Pane({
  spec,
  data,
  name,
  alt,
  onBroken,
}: {
  spec: CompareSpec;
  data: string;
  name: string;
  alt?: string;
  onBroken: () => void;
}) {
  return spec.media === "image" ? (
    <img className={styles.image} src={data} alt={alt ?? ""} onError={onBroken} />
  ) : (
    <pre className={styles.text} role="group" tabIndex={0} aria-label={alt ? `${name}: ${alt}` : name}>
      {data}
    </pre>
  );
}

/** Two states of a screen or a file, side by side or behind a slider. Both
 *  are read through the host; the alt text is shown under each side. */
export function CompareBlock({ spec, fallback }: { spec: CompareSpec; fallback: ReactNode }) {
  const { t } = useBlockHost();
  const sides = useSides(spec);
  const [split, setSplit] = useState(50);
  // A file that is not a decodable image would otherwise draw an empty pane.
  const [broken, setBroken] = useState<{ key: string; path: string } | null>(null);
  const pairKey = `${spec.before}|${spec.after}`;
  if (broken !== null && broken.key === pairKey && sides.status === "ready") {
    return (
      <RichBlockError
        kind="compare"
        error={t("rich_block_image_failed", { path: broken.path })}
        fallback={fallback}
      />
    );
  }
  const onBrokenBefore = () => setBroken({ key: pairKey, path: spec.before });
  const onBrokenAfter = () => setBroken({ key: pairKey, path: spec.after });
  if (sides.status === "error") {
    return <RichBlockError kind="compare" error={sides.error} fallback={fallback} />;
  }
  const caption = t("rich_block_caption_compare");
  if (sides.status === "loading") {
    return (
      <RichBlockFrame kind="compare" caption={caption} fallback={fallback}>
        <LoadingLabelView label={t("rich_block_loading_source", { path: spec.before })} />
      </RichBlockFrame>
    );
  }
  const names = spec.labels ?? [t("rich_block_compare_before"), t("rich_block_compare_after")];
  const alts = spec.alt;
  const { before, after } = sides.value;
  return (
    <RichBlockFrame kind="compare" caption={caption} fallback={fallback}>
      {spec.mode === "side" ? (
        <div className={styles.side} data-compare-mode="side">
          {(["before", "after"] as const).map((side, i) => (
            <figure key={side} className={styles.pane} data-side={side}>
              <figcaption className={styles.label}>{names[i]}</figcaption>
              <Pane
                onBroken={side === "before" ? onBrokenBefore : onBrokenAfter}
                spec={spec}
                data={side === "before" ? before : after}
                name={names[i]}
                alt={alts?.[i]}
              />
              {alts?.[i] && <p className={styles.alt}>{alts[i]}</p>}
            </figure>
          ))}
        </div>
      ) : (
        <div data-compare-mode="slider">
          <div className={styles.slider} style={{ "--compare-split": `${split}%` } as CSSProperties}>
            <div className={styles.layer} data-side="before">
              <Pane onBroken={onBrokenBefore} spec={spec} data={before} name={names[0]} alt={alts?.[0]} />
            </div>
            <div className={`${styles.layer} ${styles.top}`} data-side="after">
              <Pane onBroken={onBrokenAfter} spec={spec} data={after} name={names[1]} alt={alts?.[1]} />
            </div>
          </div>
          <input
            type="range"
            min={0}
            max={100}
            value={split}
            className={styles.range}
            aria-label={t("rich_block_compare_slider", { before: names[0], after: names[1] })}
            onChange={(e) => setSplit(Number(e.target.value))}
          />
          <div className={styles.sliderLabels}>
            <span>{names[0]}</span>
            <span>{names[1]}</span>
          </div>
          {alts && (
            <p className={styles.alt}>
              {alts[0]} / {alts[1]}
            </p>
          )}
        </div>
      )}
    </RichBlockFrame>
  );
}
