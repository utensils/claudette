import { useState } from "react";
import { useTranslation } from "react-i18next";
import { formatElapsedCompact } from "../../utils/format";
import { botName, botPicture, type BotRunState } from "../chat/bots/botRunModel";
import { storedTimeMs } from "../chat/proposalPlacement";
import { Panel } from "../factory/shared/Panel";
import { BotPictureView } from "../settings/bots/BotPictureView";
import { AgentStatus, Button, FilterChip, FilterChipGroup, Icon, Mascot } from "../ui";
import type { BotTask } from "./botHomeModel";
import { filters, matches, searchTasks, taskText, type TaskFilter } from "./taskFilters";
import styles from "./BotHome.module.css";

interface ListProps {
  tasks: BotTask[];
  projects: Map<string, string>;
  now: number;
  open: (task: BotTask) => void;
}

const glyph = {
  working: "running", waiting: "idle", needs_you: "needs-you", done: "done", failed: "stopped", stopped: "stopped",
} as const satisfies Record<BotRunState, string>;

function TaskRow({ task, project, now, open }: {
  task: BotTask;
  project?: string;
  now: number;
  open: (task: BotTask) => void;
}) {
  const { t } = useTranslation("chat");
  const { t: home, i18n } = useTranslation("botHome");
  const { agents, workspace, run, state } = task;
  const names = agents.map(botName).join(", ") || t("bot_card_label");
  const title = taskText(task) || names;
  const timestamp = storedTimeMs(run.ended_at ?? run.created_at);
  const time = !Number.isFinite(timestamp) ? "–" : run.ended_at
    ? new Date(timestamp).toLocaleString(i18n.language, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" })
    : formatElapsedCompact((now - timestamp) / 1000);
  const status = t(`bot_state_${state}`);
  function hint() {
    if (state === "waiting") return home("waiting");
    if (state !== "needs_you") return status;
    if (run.question?.problem?.why === "commit_kept_moving") return home("changed");
    if (run.question) return home("retryNeeded");
    return t("bot_answer_question");
  }
  return (
    <button className={styles.row} type="button" onClick={() => open(task)} aria-haspopup="dialog">
      <BotPictureView picture={agents.length ? botPicture(agents[0]) : null} />
      <bdi className={styles.names} title={names}>{names}</bdi>
      <span className={styles.request}>
        <bdi className={styles.clip} title={title}>{title}</bdi>
        <span className={styles.clip}>
          {project ?? workspace.name} · <span className={styles.branch}>{workspace.branch_name || workspace.name}</span>
        </span>
      </span>
      <span className={styles.status}>
        <AgentStatus state={glyph[state]} decorative />
        <span className={styles.clip}>{hint()}</span>
      </span>
      <span className={styles.time}>{time}</span>
      <Icon name="chevron-right" size={14} className={styles.chevron} />
    </button>
  );
}

export function TaskList({ tasks, projects, open, now }: ListProps) {
  return tasks.map((task) => (
    <TaskRow key={task.run.id} task={task} project={projects.get(task.workspace.repository_id)} open={open} now={now} />
  ));
}

export function History({ filter, change, midnight, ...props }: ListProps & {
  filter: TaskFilter;
  change: (filter: TaskFilter) => void;
  midnight: number;
}) {
  const { t } = useTranslation("botHome");
  const { t: chat } = useTranslation("chat");
  const { t: dash } = useTranslation("dashboard");
  const { t: factory } = useTranslation("factoryOverview");
  const [query, setQuery] = useState("");
  const [limit, setLimit] = useState(50);
  const found = searchTasks(props.tasks, query, props.projects);
  const shown = found.filter((task) => matches(task, filter, midnight));
  const options: TaskFilter[] = [...filters];
  if (filter === "today" || filter === "finished") options.push(filter);
  function label(key: TaskFilter) {
    if (key === "all") return dash("filter_all");
    if (key === "today") return t("today");
    if (key === "finished") return factory("finished.title");
    return chat(`bot_state_${key}`);
  }
  return (
    <>
      <label className={styles.search}>
        <Icon name="search" />
        <input type="search" aria-label={t("search")} placeholder={t("search")} value={query}
          onChange={(e) => { setQuery(e.target.value); setLimit(50); }} />
      </label>
      <FilterChipGroup className={styles.chips} aria-label={dash("status_filter_label")}>
        {options.map((key) => (
          <FilterChip key={key} selected={key === filter} count={found.filter((task) => matches(task, key, midnight)).length}
            onSelect={() => { change(key); setLimit(50); }}>{label(key)}</FilterChip>
        ))}
      </FilterChipGroup>
      <Panel title={filter === "all" ? t("allTasks") : label(filter)} count={shown.length} className={styles.panel}>
        <TaskList {...props} tasks={shown.slice(0, limit)} />
        {!shown.length && <div className={styles.empty}><Mascot pose="idle" size={32} />{t("noMatches")}</div>}
        {shown.length > limit && <Button variant="ghost" onClick={() => setLimit(limit + 50)}>{t("more")}</Button>}
      </Panel>
    </>
  );
}
