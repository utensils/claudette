import { useTranslation } from "react-i18next";
import { formatElapsedCompact } from "../../utils/format";
import { storedTimeMs } from "../chat/proposalPlacement";
import { Panel } from "../factory/shared/Panel";
import { Sparkline } from "../factory/shared/Sparkline";
import { AgentStatus, Button, Icon, Mascot, StatTile } from "../ui";
import type { BotTask } from "./botHomeModel";
import { BotSpend } from "./BotSpend";
import { finishTrend, matches, type TaskFilter } from "./taskFilters";
import { TaskList } from "./TaskList";
import styles from "./BotHome.module.css";

interface Props {
  tasks: BotTask[];
  projects: Map<string, string>;
  now: number;
  midnight: number;
  revision: number;
  loading: boolean;
  open: (task: BotTask) => void;
  show: (filter: TaskFilter) => void;
}

export function BotOverview({ show, midnight, revision, loading, ...props }: Props) {
  const { t } = useTranslation("botHome");
  const { t: factory } = useTranslation("factoryOverview");
  const select = (filter: TaskFilter) => props.tasks.filter((task) => matches(task, filter, midnight));
  const needs = select("needs_you");
  const oldest = needs.reduce((age, { run }) =>
    Math.max(age, (props.now - storedTimeMs(run.created_at)) / 1000 || 0), 0);
  const working = select("working");
  const waiting = select("waiting");
  const finished = select("finished");
  const today = select("today");
  const rows = (tasks: BotTask[], empty: string) => tasks.length
    ? <TaskList {...props} tasks={tasks} />
    : <p className={styles.empty}>{empty}</p>;

  return (
    <>
      <div className={styles.tiles}>
        <StatTile caption={factory("needs.title")} opensDialog={false} onOpen={() => show("needs_you")}
          context={needs.length ? t("oldest", { age: formatElapsedCompact(oldest) }) : factory("tiles.waiting_none")}
          metric={<span className={styles.metric}>{needs.length}<AgentStatus state={needs.length ? "needs-you" : "idle"} size="2x" decorative /></span>} />
        <StatTile caption={factory("working.title")} opensDialog={false} onOpen={() => show("working")}
          context={factory("next.title") + " · " + waiting.length}
          metric={<span className={styles.metric}>{working.length}<AgentStatus state={working.length ? "running" : "idle"} size="2x" decorative /></span>} />
        <StatTile caption={t("today")} context={t("trendShort")} opensDialog={false} onOpen={() => show("today")}
          metric={<span className={styles.metric}>{today.length}
            <Sparkline values={finishTrend(finished, props.now)} kind="bars" label={t("trend")} />
          </span>} />
        <BotSpend tasks={loading ? [] : props.tasks} midnight={midnight} refresh={revision} finished={finished.length} />
      </div>
      <div className={styles.pair}>
        <Panel className={styles.panel} title={factory("needs.title")} count={needs.length}
          glyph={<Mascot pose={needs.length ? "needs-you" : "idle"} size={32} />}>
          {rows(needs, factory("needs.empty"))}
        </Panel>
        <Panel className={styles.panel} title={factory("next.title")} count={waiting.length} glyph={<Icon name="clock" />}>
          {rows(waiting, factory("next.empty"))}
        </Panel>
      </div>
      <Panel className={styles.panel} title={factory("working.title")} count={working.length}
        glyph={<AgentStatus state={working.length ? "running" : "idle"} decorative />} note={t("elapsed")}>
        {rows(working, t("idle"))}
      </Panel>
      <Panel className={styles.panel} title={factory("finished.title")} count={finished.length}
        glyph={<AgentStatus state="done" decorative />}
        note={finished.length > 3 && <Button size="sm" variant="ghost" onClick={() => show("finished")}>{t("viewAll")}</Button>}>
        {rows(finished.slice(0, 3), factory("finished.empty"))}
      </Panel>
    </>
  );
}
