import { useBlockT } from "./host";
import styles from "./RichBlock.module.css";

/** The footer line that cites where a block's numbers came from. A label is
 *  shown, never fetched; a missing one says so quietly. */
export function SourceLine({ source, asOf }: { source?: string; asOf?: string }) {
  const t = useBlockT();
  return (
    <span className={styles.sourceLine} data-source={source ? "given" : "missing"}>
      {source ? t("rich_block_source_from", { source }) : t("rich_block_no_source")}
      {asOf && <span className={styles.asOf}>{t("rich_block_as_of", { date: asOf })}</span>}
    </span>
  );
}
