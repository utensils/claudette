import { useTranslation } from "react-i18next";
import { AgentStatus, Icon } from "../../ui";
import type { FactoryOverview } from "../../../types/factory";
import { Panel } from "../shared/Panel";
import { nextGlyph, waitsView } from "./overviewModel";
import { useOverviewFormat } from "./useOverviewFormat";
import { TaskTitleLink } from "./TaskTitleLink";
import styles from "./FactoryOverview.module.css";

/** The queue in the order the lead will start it, each with the one thing it waits on. */
export function UpNextPanel({ factoryId, overview }: { factoryId: string; overview: FactoryOverview }) {
  const { t, msg } = useOverviewFormat();
  const { t: tf } = useTranslation("factory");
  return (
    <Panel
      title={t("next.title")}
      titleId="overview-next-title"
      glyph={<Icon name="sort" size={14} />}
      count={overview.up_next.length}
      note={t("next.note")}
    >
      {overview.up_next.length === 0 ? (
        <p className={styles.empty}>{t("next.empty")}</p>
      ) : (
        <ul className={styles.rows}>
          {overview.up_next.map((item) => {
            const why = waitsView(item.waits_on, overview.capacity_left);
            return (
              <li key={item.task_id} className={styles.row} data-task-id={item.task_id} data-waits={item.waits_on.kind}>
                <AgentStatus state={nextGlyph(item)} decorative />
                <span className={styles.rowTitle}>
                  <TaskTitleLink factoryId={factoryId} taskId={item.task_id}>
                    {item.title}
                  </TaskTitleLink>
                  {item.stage !== "backlog" && ` · ${tf(`stage.${item.stage}`)}`}
                </span>
                {item.risk === "risky" && (
                  <span className={styles.risky} title={tf("risk.risky")}>
                    <Icon name="warning" size={14} label={tf("risk.risky")} />
                  </span>
                )}
                <span className={styles.why}>{msg(why.msg, { texts: why.texts })}</span>
              </li>
            );
          })}
        </ul>
      )}
    </Panel>
  );
}
