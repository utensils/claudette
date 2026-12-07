import { useMemo, useState, type KeyboardEvent, type PointerEvent, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { RichBlockFrame } from "./RichBlockFrame";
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
  const { t } = useTranslation("chat");
  const { ref, width } = useElementWidth<HTMLDivElement>(560);
  const [active, setActive] = useState<number | null>(null);
  const unit = spec.series[0].unit;
  const n = spec.x.length;

  const geo = useMemo(() => {
    const scale = niceScale(spec.series.flatMap((s) => s.values));
    const tickText = scale.ticks.map((v) => withUnit(formatNumber(v), unit));
    const padLeft = Math.max(...tickText.map((s) => s.length)) * AXIS_CHAR_PX + 10;
    const plotW = Math.max(40, width - padLeft - PAD_RIGHT);
    const plotH = HEIGHT - PAD_TOP - PAD_BOTTOM;
    const y = (v: number) => PAD_TOP + plotH - ((v - scale.min) / (scale.max - scale.min)) * plotH;
    const slotW = plotW / n;
    const xCenter = (i: number) =>
      spec.type === "bar" || n === 1 ? padLeft + slotW * (i + 0.5) : padLeft + (i * plotW) / (n - 1);
    return { scale, tickText, padLeft, plotW, y, slotW, xCenter, labels: visibleLabelIndices(spec.x, plotW) };
  }, [spec, width, n, unit]);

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
          value: withUnit(formatNumber(spec.series[0].values[spec.highlight.index]), unit),
        })
      : null,
  ]
    .filter(Boolean)
    .join(". ");

  const onPointerMove = (e: PointerEvent<SVGSVGElement>) => {
    const box = e.currentTarget.getBoundingClientRect();
    const offset = e.clientX - box.left - geo.padLeft;
    if (offset < 0 || offset > geo.plotW) return setActive(null);
    setActive(slotAt(offset, geo.plotW, n, spec.type));
  };
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
      e.preventDefault();
      const step = e.key === "ArrowRight" ? 1 : -1;
      setActive((cur) => Math.min(n - 1, Math.max(0, (cur ?? (step > 0 ? -1 : n)) + step)));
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
    const hx = geo.xCenter(hl.index);
    const hy = geo.y(spec.series[0].values[hl.index]);
    const rightHalf = hx > geo.padLeft + geo.plotW / 2;
    annotation = (
      <>
        {spec.type === "line" && (
          <rect x={hx - 3} y={hy - 3} width={6} height={6} className={styles.highlightPoint} />
        )}
        {hl.label && (
          <text
            x={rightHalf ? hx - 6 : hx + 6}
            y={Math.max(11, hy - 6)}
            textAnchor={rightHalf ? "end" : "start"}
            className={styles.annotation}
          >
            {hl.label}
          </text>
        )}
      </>
    );
  }

  const tipLeft = active === null ? 0 : Math.min(Math.max(geo.xCenter(active), 70), width - 70);

  return (
    <RichBlockFrame
      kind="chart"
      caption={spec.caption ?? spec.series.map((s) => s.name).join(" · ")}
      fallback={fallback}
      copyText={() => chartCsv(spec)}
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
            {active !== null &&
              (spec.type === "bar" ? (
                <rect
                  x={geo.xCenter(active) - geo.slotW / 2}
                  y={PAD_TOP}
                  width={geo.slotW}
                  height={HEIGHT - PAD_TOP - PAD_BOTTOM}
                  className={styles.hoverBand}
                />
              ) : (
                <line
                  x1={geo.xCenter(active)}
                  x2={geo.xCenter(active)}
                  y1={PAD_TOP}
                  y2={HEIGHT - PAD_BOTTOM}
                  className={styles.hoverLine}
                />
              ))}
            {marks}
            {annotation}
            {geo.labels.map((i) => (
              <text key={i} x={geo.xCenter(i)} y={HEIGHT - 6} textAnchor="middle" className={styles.axis}>
                {spec.x[i]}
              </text>
            ))}
          </svg>
        </div>
        {active !== null && (
          <div className={styles.tooltip} style={{ left: tipLeft }} aria-hidden="true">
            <div className={styles.tipX}>{spec.x[active]}</div>
            {spec.series.map((s, si) => (
              <div key={si} className={styles.tipRow}>
                <span className={styles.tipValue}>{withUnit(formatNumber(s.values[active]), s.unit)}</span>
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
