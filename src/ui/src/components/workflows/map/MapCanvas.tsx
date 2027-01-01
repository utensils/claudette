import { useId, type ReactNode } from "react";
import { cx } from "../../ui/cx";
import type { MapText } from "./describe";
import type { Layout, PlacedLine } from "./layout";
import { ASK_KEY } from "./topology";
import type { LineInfo, MapSlots } from "./types";
import styles from "./WorkflowMap.module.css";

export interface MapCanvasProps extends Pick<MapSlots, "lineTone" | "lineControl"> {
  layout: Layout;
  text: MapText;
  /** Room kept above the first step, for the start marker. */
  top: number;
  startKey: string;
  renderStep: (key: string, style: { left: number; top: number; width: number; height: number }) => ReactNode;
}

const idOf = (key: string) => (key === ASK_KEY ? null : key.slice(2));

const lineInfo = (line: PlacedLine): LineInfo => ({
  from: idOf(line.from),
  to: idOf(line.to),
  outcomes: line.outcomes,
  drop: line.drop,
});

export function MapCanvas({ layout, text, top, startKey, renderStep, lineTone, lineControl }: MapCanvasProps) {
  const arrow = useId();
  const start = layout.nodes.find((n) => n.key === startKey);
  const tones = [undefined, "done", "running", "idle"] as const;
  const marker = (tone: (typeof tones)[number]) => `${arrow}${tone ?? "plain"}`;
  return (
    <div className={styles.canvas} style={{ width: layout.width, height: layout.height }}>
      <svg className={styles.lines} width={layout.width} height={layout.height} aria-hidden="true">
        <defs>
          {tones.map((tone) => (
            <marker
              key={tone ?? "plain"}
              id={marker(tone)}
              className={cx(styles.arrow, tone && styles[`line_${tone}`])}
              viewBox="0 0 8 8"
              refX="7"
              refY="4"
              markerWidth="8"
              markerHeight="8"
              markerUnits="userSpaceOnUse"
              orient="auto"
            >
              <path d="M0 0L8 4L0 8z" />
            </marker>
          ))}
        </defs>
        {start && (
          <path
            className={styles.line}
            d={`M${layout.dropX} ${top - 10}V${start.y - 1}`}
            markerEnd={`url(#${marker(undefined)})`}
          />
        )}
        {layout.lines.map((line) => {
          const tone = lineTone?.(lineInfo(line));
          return (
            <path
              key={line.id}
              data-line={line.id}
              className={cx(styles.line, !line.drop && styles.detour, tone && styles[`line_${tone}`])}
              d={`M${line.points.map(([x, y]) => `${x} ${y}`).join("L")}`}
              markerEnd={`url(#${marker(tone)})`}
            />
          );
        })}
      </svg>
      {start && (
        <span className={styles.startMarker} style={{ left: layout.dropX }} aria-hidden="true">
          {text.start}
        </span>
      )}
      {layout.lines.map(
        (line) =>
          line.label && (
            <span
              key={line.id}
              className={styles.label}
              style={{ left: line.label.x, top: line.label.y, width: line.label.w, height: line.label.h }}
              aria-hidden="true"
            >
              {text.labels.get(line.id)}
            </span>
          ),
      )}
      {layout.nodes.map((node) => renderStep(node.key, { left: node.x, top: node.y, width: node.w, height: node.h }))}
      {lineControl &&
        layout.lines.map((line) => {
          const control = lineControl(lineInfo(line));
          return (
            control && (
              <span key={line.id} className={styles.control} style={{ left: line.anchor[0], top: line.anchor[1] }}>
                {control}
              </span>
            )
          );
        })}
    </div>
  );
}
