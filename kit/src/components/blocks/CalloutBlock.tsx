import { Icon, type IconName } from "../ui/Icon";
import { useBlockT } from "./host";
import type { CalloutKind, CalloutSpec } from "./types";
import styles from "./CalloutBlock.module.css";

const GLYPH: Record<CalloutKind, IconName> = {
  ask: "flag",
  risk: "warning",
  note: "file-text",
  caveat: "lines",
};

/** The ask, a risk, a note or a caveat: a glyph and a word, never colour alone. */
export function CalloutBlock({ spec }: { spec: CalloutSpec }) {
  const t = useBlockT();
  const word = t(`rich_block_callout_${spec.level}`);
  return (
    <div className={styles.callout} data-rich-block="callout" data-callout={spec.level} role="note">
      <Icon name={GLYPH[spec.level]} size={16} className={styles.glyph} />
      <div className={styles.text}>
        <span className={styles.word}>{word}</span>
        {": "}
        {spec.text}
        {spec.by && <span className={styles.by}>{t("rich_block_callout_by", { by: spec.by })}</span>}
      </div>
    </div>
  );
}
