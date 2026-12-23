import type { CSSProperties, ReactNode } from "react";
import { useBlockT } from "./host";
import { RichBlockFrame } from "./RichBlockFrame";
import { SourceLine } from "./SourceLine";
import { metricsMarkdown } from "./copyText";
import type { MetricTile, MetricsSpec } from "./types";
import styles from "./MetricsBlock.module.css";

const SPARK_W = 56;
const SPARK_H = 20;

/** Bar sparkline: data-base bars, the last one a brighter neutral (never coral). */
export function Sparkline({ values }: { values: number[] }) {
  const lo = Math.min(0, ...values);
  const hi = Math.max(0, ...values);
  const span = hi - lo || 1;
  const bw = SPARK_W / values.length;
  const zero = SPARK_H - ((0 - lo) / span) * SPARK_H;
  return (
    <svg width={SPARK_W} height={SPARK_H} aria-hidden="true" className={styles.spark}>
      {values.map((v, i) => {
        const y = SPARK_H - ((v - lo) / span) * SPARK_H;
        const h = Math.max(0.5, Math.abs(zero - y));
        return (
          <rect
            key={i}
            x={i * bw + 0.5}
            y={Math.min(Math.min(y, zero), SPARK_H - h)}
            width={Math.max(0.5, bw - 1.5)}
            height={h}
            className={i === values.length - 1 ? styles.sparkLast : styles.sparkBar}
          />
        );
      })}
    </svg>
  );
}

function Tile({ tile }: { tile: MetricTile }) {
  return (
    <div className={styles.tile}>
      <div className={styles.label}>{tile.label}</div>
      <div className={styles.value}>{tile.value}</div>
      {tile.series && (
        <div className={styles.sparkSlot}>
          <Sparkline values={tile.series} />
        </div>
      )}
      {tile.delta && (
        <div className={styles.delta} data-tone={tile.tone}>
          {tile.delta}
        </div>
      )}
    </div>
  );
}

export function MetricsBlock({ spec, fallback }: { spec: MetricsSpec; fallback: ReactNode }) {
  const t = useBlockT();
  const cols = { "--rb-cols": spec.items.length } as CSSProperties;
  return (
    <RichBlockFrame
      kind="metrics"
      caption={spec.caption ?? t("rich_block_caption_metrics")}
      fallback={fallback}
      copyText={() => metricsMarkdown(spec)}
      footer={<SourceLine source={spec.source} asOf={spec.asOf} />}
    >
      <div className={styles.tiles} style={cols} data-count={spec.items.length}>
        {spec.items.map((tile, i) => (
          <Tile key={i} tile={tile} />
        ))}
      </div>
    </RichBlockFrame>
  );
}
