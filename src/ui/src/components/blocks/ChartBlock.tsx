import { useMemo, useState, type KeyboardEvent, type PointerEvent, type ReactNode } from "react";
import { useBlockT } from "./host";
import { RichBlockFrame } from "./RichBlockFrame";
import { SourceLine } from "./SourceLine";
import { chartCsv } from "./copyText";
import { niceScale, slotAt, visibleLabelIndices } from "./chartGeometry";
import { formatNumber, withUnit } from "./format";
import { useElementWidth } from "./useElementWidth";
import type { ChartSpec } from "./types";
import styles from "./ChartBlock.module.css";

const HEIGHT = 180;
const PAD_TOP = 18;
const PAD_BOTTOM = 22;
const PAD_RIGHT = 8;
const AXIS_CHAR_PX = 7;

function seriesClass(type: ChartSpec["type"], i: number): string {
  const set = type === "bar" ? [styles.bar0, styles.bar1, styles.bar2] : [styles.line0, styles.line1, styles.line2];
  return set[i] ?? set[0];
}

export function ChartBlock({ spec, fallback }: { spec: ChartSpec; fallback: ReactNode }) {
  const t = useBlockT();
  const { ref, width } = useElementWidth<HTMLDivElement>(560);
  const [active, setActive] = useState<number | null>(null);
  const firstUnit = spec.series[0].unit;
  const axisUnit = spec.series.every((s) => s.unit === firstUnit) ? firstUnit : undefined;
  const n = spec.x.length;
  const activeIndex = active !== null && active < n ? active : null;

  const geo = useMemo(() => {
    const scale = niceScale(spec.series.flatMap((s) => s.values));
    const tickText = scale.ticks.map((v) => withUnit(formatNumber(v), axisUnit));
    const padLeft = Math.max(...tickText.map((s) => s.length)) * AXIS_CHAR_PX + 10;
    const plotW = Math.max(40, width - padLeft - PAD_RIGHT);
    const plotH = HEIGHT - PAD_TOP - PAD_BOTTOM;
    const y = (v: number) => PAD_TOP + plotH - ((v - scale.min) / (scale.max - scale.min)) * plotH;
    const slotW = plotW / n;
    const xCenter = (i: number) =>
      spec.type === "bar" || n === 1 ? padLeft + slotW * (i + 0.5) : padLeft + (i * plotW) / (n - 1);
    return { scale, tickText, padLeft, plotW, y, slotW, xCenter, labels: visibleLabelIndices(spec.x, plotW) };
  }, [spec, width, n, axisUnit]);

  const ariaLabel = [
    t(spec.type === "bar" ? "rich_block_chart_aria_bar" : "rich_block_chart_aria_line", {
      series: spec.series.map((s) => s.name).join(", "),
      count: n,
      first: spec.x[0],
      last: spec.x[n - 1],
    }),
    spec.highlight
      ? t("rich_block_chart_aria_highlight", {
          x: spec.x[spec.highlight.index],
          value: withUnit(formatNumber(spec.series[0].values[spec.highlight.index]), firstUnit),
        })
      : null,
  ]
    .filter(Boolean)
    .join(". ");

  const onPointerMove = (e: PointerEvent<SVGSVGElement>) => {
    const box = e.currentTarget.getBoundingClientRect();
    const scaleX = box.width > 0 ? width / box.width : 1;
    const offset = (e.clientX - box.left) * scaleX - geo.padLeft;
    if (offset < 0 || offset > geo.plotW) return setActive(null);
    setActive(slotAt(offset, geo.plotW, n, spec.type));
  };
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
      e.preventDefault();
      const step = e.key === "ArrowRight" ? 1 : -1;
      setActive((cur) => {
        const valid = cur !== null && cur < n ? cur : null;
        return Math.min(n - 1, Math.max(0, (valid ?? (step > 0 ? -1 : n)) + step));
      });
    } else if (e.key === "Escape") {
      setActive(null);
    }
  };

  const zeroY = geo.y(Math.max(geo.scale.min, Math.min(0, geo.scale.max)));
  const hl = spec.highlight;
  const groupW = geo.slotW * 0.64;
  const barW = groupW / spec.series.length;

  const marks =
    spec.type === "bar"
      ? spec.series.map((s, si) =>
          s.values.map((v, i) => {
            const x = geo.xCenter(i) - groupW / 2 + si * barW;
            const yv = geo.y(v);
            const isHl = hl?.index === i && si === 0;
            return (
              <rect
                key={`${si}-${i}`}
                x={x}
                y={Math.min(yv, zeroY)}
                width={Math.max(1, barW - (spec.series.length > 1 ? 1 : 0))}
                height={Math.max(0.5, Math.abs(zeroY - yv))}
                className={isHl ? styles.highlightBar : seriesClass("bar", si)}
              />
            );
          }),
        )
      : n === 1
        ? spec.series.map((s, si) => (
            <rect
              key={si}
              x={geo.xCenter(0) - 2}
              y={geo.y(s.values[0]) - 2}
              width={4}
              height={4}
              className={styles.point}
            />
          ))
        : spec.series.map((s, si) => (
          <path
            key={si}
            d={s.values.map((v, i) => `${i ? "L" : "M"}${geo.xCenter(i).toFixed(1)} ${geo.y(v).toFixed(1)}`).join(" ")}
            className={seriesClass("line", si)}
          />
        ));

  let annotation: ReactNode = null;
  if (hl) {
    const hx =
      spec.type === "bar" && spec.series.length > 1
        ? geo.xCenter(hl.index) - groupW / 2 + barW / 2
        : geo.xCenter(hl.index);
    const hv = spec.series[0].values[hl.index];
    const hy = geo.y(hv);
    const rightHalf = hx > geo.padLeft + geo.plotW / 2;
    const labelY = hv < 0 ? Math.min(HEIGHT - PAD_BOTTOM - 2, hy + 12) : Math.max(11, hy - 6);
    annotation = (
      <>
        {spec.type === "line" && (
          <rect x={hx - 3} y={hy - 3} width={6} height={6} className={styles.highlightPoint} />
        )}
        {hl.label && (
          <text
            x={rightHalf ? hx - 6 : hx + 6}
            y={labelY}
            textAnchor={rightHalf ? "end" : "start"}
            className={styles.annotation}
          >
            {hl.label}
          </text>
        )}
      </>
    );
  }

  const tipHalf = Math.min(70, width / 2);
  const tipLeft =
    activeIndex === null
      ? 0
      : Math.min(Math.max(geo.xCenter(activeIndex), tipHalf), width - tipHalf);
  const liveSummary =
    activeIndex === null
      ? ""
      : `${spec.x[activeIndex]}: ${spec.series
          .map((s) => `${s.name} ${withUnit(formatNumber(s.values[activeIndex]), s.unit)}`)
          .join(", ")}`;

  const xLabelAnchor = (i: number): "start" | "middle" | "end" => {
    if (n <= 1) return "middle";
    const halfW = (spec.x[i].length * AXIS_CHAR_PX) / 2;
    const cx = geo.xCenter(i);
    if (i === n - 1 && (spec.type === "line" || cx + halfW > width - 2)) return "end";
    if (i === 0 && (spec.type === "line" || cx - halfW < geo.padLeft - 2)) return "start";
    return "middle";
  };

  return (
    <RichBlockFrame
      kind="chart"
      caption={spec.caption ?? spec.series.map((s) => s.name).join(" · ")}
      fallback={fallback}
      copyText={() => chartCsv(spec)}
      footer={<SourceLine source={spec.source} asOf={spec.asOf} />}
    >
      {spec.title && <div className={styles.title}>{spec.title}</div>}
      <div ref={ref} className={styles.plot}>
        <div
          role="img"
          aria-label={ariaLabel}
          tabIndex={0}
          className={styles.focusTarget}
          onKeyDown={onKeyDown}
          onBlur={() => setActive(null)}
        >
          <svg
            width={width}
            height={HEIGHT}
            viewBox={`0 0 ${width} ${HEIGHT}`}
            aria-hidden="true"
            onPointerMove={onPointerMove}
            onPointerLeave={() => setActive(null)}
          >
            {geo.scale.ticks.map((v, i) => (
              <g key={i}>
                <line x1={geo.padLeft} x2={width - PAD_RIGHT} y1={geo.y(v)} y2={geo.y(v)} className={styles.grid} />
                <text x={geo.padLeft - 6} y={geo.y(v) + 4} textAnchor="end" className={styles.axis}>
                  {geo.tickText[i]}
                </text>
              </g>
            ))}
            {activeIndex !== null &&
              (spec.type === "bar" ? (
                <rect
                  x={geo.xCenter(activeIndex) - geo.slotW / 2}
                  y={PAD_TOP}
                  width={geo.slotW}
                  height={HEIGHT - PAD_TOP - PAD_BOTTOM}
                  className={styles.hoverBand}
                />
              ) : (
                <line
                  x1={geo.xCenter(activeIndex)}
                  x2={geo.xCenter(activeIndex)}
                  y1={PAD_TOP}
                  y2={HEIGHT - PAD_BOTTOM}
                  className={styles.hoverLine}
                />
              ))}
            {marks}
            {annotation}
            {geo.labels.map((i) => (
              <text
                key={i}
                x={geo.xCenter(i)}
                y={HEIGHT - 6}
                textAnchor={xLabelAnchor(i)}
                className={styles.axis}
              >
                {spec.x[i]}
              </text>
            ))}
          </svg>
        </div>
        <div className={styles.srOnly} aria-live="polite">
          {liveSummary}
        </div>
        {activeIndex !== null && (
          <div className={styles.tooltip} style={{ left: tipLeft }} aria-hidden="true">
            <div className={styles.tipX}>{spec.x[activeIndex]}</div>
            {spec.series.map((s, si) => (
              <div key={si} className={styles.tipRow}>
                <span className={styles.tipValue}>{withUnit(formatNumber(s.values[activeIndex]), s.unit)}</span>
                <span className={styles.tipName}>{s.name}</span>
              </div>
            ))}
          </div>
        )}
      </div>
      <div className={styles.legend}>
        {spec.series.map((s, si) => (
          <span key={si} className={styles.legendItem}>
            <i className={`${styles.swatch} ${styles[`swatch_${spec.type}${si}`]}`} aria-hidden="true" />
            {s.name}
          </span>
        ))}
        {hl && (
          <span className={styles.legendItem}>
            <i className={`${styles.swatch} ${styles.swatchHighlight}`} aria-hidden="true" />
            {hl.label ?? spec.x[hl.index]}
          </span>
        )}
      </div>
    </RichBlockFrame>
  );
}
