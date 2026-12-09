import type { ReactNode } from "react";
import { RichBlockFrame } from "./RichBlockFrame";
import { choiceMarkdown } from "./copyText";
import { useBlockHost } from "./host";
import type { ChoiceOption, ChoiceSpec } from "./types";
import styles from "./ChoiceBlock.module.css";

function Badge({ label }: { label: string }) {
  return <span className={styles.badge}>{label}</span>;
}

/**
 * Two to four options set against the same criteria. Choose hands the pick
 * to the host as a reply; it never blocks anything. The recommended option
 * is the only coral in the block. A table at width, a stack of cards under
 * 480px (both are in the DOM; the container query hides one).
 */
export function ChoiceBlock({ spec, fallback }: { spec: ChoiceSpec; fallback: ReactNode }) {
  const host = useBlockHost();
  const { t, choose } = host;
  const pick = (o: ChoiceOption) =>
    choose?.({ optionId: o.id, optionName: o.name, caption: spec.caption });
  return (
    <RichBlockFrame
      kind="choice"
      caption={spec.caption}
      fallback={fallback}
      copyText={() => choiceMarkdown(spec)}
      footer={
        choose && (
          <>
            <span className={styles.note}>{t("rich_block_choice_note")}</span>
            <span className={styles.buttons}>
              {spec.options.map((o) => (
                <button
                  key={o.id}
                  type="button"
                  className={styles.choose}
                  data-primary={o.recommended || undefined}
                  data-choose={o.id}
                  aria-label={t("rich_block_choose_named", { id: o.id, name: o.name })}
                  onClick={() => pick(o)}
                >
                  {t("rich_block_choose", { id: o.id })}
                </button>
              ))}
            </span>
          </>
        )
      }
    >
      <div className={styles.scroll} data-choice-layout="table">
        <table className={styles.table}>
          <thead>
            <tr>
              <th scope="col">{t("rich_block_choice_criterion")}</th>
              {spec.options.map((o) => (
                <th key={o.id} scope="col" className={o.recommended ? styles.rec : undefined}>
                  {o.id} · {o.name}
                  {o.recommended && <Badge label={t("rich_block_recommended")} />}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {spec.criteria.map((c, ci) => (
              <tr key={ci}>
                <th scope="row">{c}</th>
                {spec.options.map((o) => (
                  <td key={o.id} className={o.recommended ? styles.rec : undefined}>
                    {o.cells[ci]}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <ul className={styles.cards} data-choice-layout="cards">
        {spec.options.map((o) => (
          <li key={o.id} className={styles.card} data-recommended={o.recommended || undefined}>
            <div className={styles.cardHead}>
              <span className={styles.cardName}>
                {o.id} · {o.name}
              </span>
              {o.recommended && <Badge label={t("rich_block_recommended")} />}
            </div>
            <dl className={styles.cardList}>
              {spec.criteria.map((c, ci) => (
                <div key={ci} className={styles.cardRow}>
                  <dt>{c}</dt>
                  <dd>{o.cells[ci]}</dd>
                </div>
              ))}
            </dl>
          </li>
        ))}
      </ul>
    </RichBlockFrame>
  );
}
