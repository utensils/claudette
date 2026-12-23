import type { ReactNode } from "react";
import { useBlockT } from "./host";
import { AgentStatusGlyph } from "../ui/AgentStatusGlyph";
import { RichBlockFrame } from "./RichBlockFrame";
import { statusMarkdown } from "./copyText";
import { canonicalStatus, statusGlyph } from "./statusState";
import type { StatusSpec } from "./types";
import styles from "./StatusBlock.module.css";

export function StatusBlock({ spec, fallback }: { spec: StatusSpec; fallback: ReactNode }) {
  const t = useBlockT();
  return (
    <RichBlockFrame
      kind="status"
      caption={spec.caption ?? t("rich_block_caption_status")}
      fallback={fallback}
      copyText={() => statusMarkdown(spec)}
    >
      <ul className={styles.list}>
        {spec.items.map((item, i) => {
          const canon = canonicalStatus(item.state);
          const label = canon ? t(`rich_status_${canon}`) : item.state;
          return (
            <li key={i} className={styles.row} data-state={canon ?? "unknown"}>
              <AgentStatusGlyph state={statusGlyph(item.state)} label={label} />
              <span className={styles.name}>{item.name}</span>
              {item.meta && <span className={styles.meta}>{item.meta}</span>}
            </li>
          );
        })}
      </ul>
    </RichBlockFrame>
  );
}
