import type { CSSProperties, ReactNode } from "react";
import { RichBlockFrame } from "./RichBlockFrame";
import { useBlockHost } from "./host";
import { planLayout } from "./planLayout";
import type { PlanSpec } from "./types";
import styles from "./PlanBlock.module.css";

/** Short weekday names, Monday first, in the viewer's locale. */
function weekdayLabel(index: number): string {
  // 2024-01-01 was a Monday.
  return new Date(2024, 0, 1 + index).toLocaleDateString(undefined, { weekday: "short" });
}

/**
 * Steps against days or weeks with a today line from the host's clock. Coral
 * marks the one step users will see; the name column shrinks under 480px.
 */
export function PlanBlock({ spec, fallback }: { spec: PlanSpec; fallback: ReactNode }) {
  const { t, now } = useBlockHost();
  const layout = planLayout(spec, now());
  const columnLabel = (i: number): string =>
    spec.unit === "week"
      ? i === 0
        ? t("rich_block_plan_this_week")
        : t("rich_block_plan_weeks_ahead", { n: i })
      : weekdayLabel(layout.columnIds[i]);
  const hasVisible = spec.steps.some((s) => s.visible);
  const grid = {
    "--plan-cols": layout.columns,
    "--plan-today": layout.today,
  } as CSSProperties;
  return (
    <RichBlockFrame
      kind="plan"
      caption={spec.caption}
      fallback={fallback}
      copyText={() => spec.steps.map((s) => `- ${s.name}`).join("\n")}
      footer={
        <>
          <span>{t("rich_block_plan_today_note")}</span>
          {hasVisible && <span>{t("rich_block_plan_visible_note")}</span>}
        </>
      }
    >
      <div className={styles.plan} style={grid} data-unit={spec.unit}>
        <div className={styles.row} aria-hidden="true">
          <span />
          <span className={styles.axis}>
            {layout.columnIds.map((_, i) => (
              <span key={i} className={styles.tick}>
                <span className={styles.tickFull}>{columnLabel(i)}</span>
                {/* Seven-letter-wide columns collide in a narrow chat: one letter there. */}
                <span className={styles.tickShort}>{columnLabel(i).charAt(0)}</span>
              </span>
            ))}
          </span>
        </div>
        <ol className={styles.steps}>
          {spec.steps.map((s, i) => {
            const bar = layout.bars[i];
            const first = columnLabel(bar.startCol);
            const last = columnLabel(Math.max(bar.startCol, bar.startCol + bar.span - 1));
            const label = [
              t("rich_block_plan_step", { name: s.name, from: first, to: last }),
              s.visible ? t("rich_block_plan_visible") : "",
            ]
              .filter(Boolean)
              .join(", ");
            return (
              <li key={i} className={styles.row} data-visible={s.visible || undefined}>
                <span className={styles.name} title={s.name}>
                  {s.name}
                </span>
                <span className={styles.track}>
                  {bar.span > 0 && (
                    <span
                      role="img"
                      aria-label={label}
                      className={styles.bar}
                      data-visible={s.visible || undefined}
                      style={{
                        left: `${(bar.startCol / layout.columns) * 100}%`,
                        width: `${(bar.span / layout.columns) * 100}%`,
                      }}
                    />
                  )}
                </span>
              </li>
            );
          })}
        </ol>
        <span className={styles.today} aria-hidden="true" data-plan-today />
      </div>
    </RichBlockFrame>
  );
}
