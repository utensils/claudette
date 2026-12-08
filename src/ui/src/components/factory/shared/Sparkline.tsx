export interface SparklineProps {
  values: readonly number[];
  kind: "bars" | "line";
  /** Accessible name; the chart has no visible text. */
  label: string;
  width?: number;
  height?: number;
  className?: string;
}

/**
 * A small chart of real values: bars or a line in the data base colour, with
 * the last point in the one highlight colour. Draws nothing under two values
 * or when every value is zero, so no fake series.
 */
export function Sparkline({ values, kind, label, width = 72, height = 20, className }: SparklineProps) {
  const finite = values.filter((v) => Number.isFinite(v));
  const max = Math.max(0, ...finite);
  if (finite.length < 2 || max <= 0) return null;
  const n = finite.length;
  const mark = 4;
  if (kind === "bars") {
    const gap = 2;
    const w = (width - gap * (n - 1)) / n;
    return (
      <svg width={width} height={height} role="img" aria-label={label} className={className}>
        {finite.map((v, i) => {
          const h = Math.max(1, (v / max) * height);
          return (
            <rect
              key={i}
              x={i * (w + gap)}
              y={height - h}
              width={w}
              height={h}
              fill={i === n - 1 ? "var(--data-highlight)" : "var(--data-base)"}
            />
          );
        })}
      </svg>
    );
  }
  const pad = mark / 2;
  const x = (i: number) => pad + (i / (n - 1)) * (width - mark);
  const y = (v: number) => height - pad - (v / max) * (height - mark);
  const points = finite.map((v, i) => `${x(i).toFixed(1)},${y(v).toFixed(1)}`).join(" ");
  return (
    <svg width={width} height={height} role="img" aria-label={label} className={className}>
      <polyline points={points} fill="none" stroke="var(--data-base)" strokeWidth={1.5} />
      <rect
        x={x(n - 1) - mark / 2}
        y={y(finite[n - 1]) - mark / 2}
        width={mark}
        height={mark}
        fill="var(--data-highlight)"
      />
    </svg>
  );
}
