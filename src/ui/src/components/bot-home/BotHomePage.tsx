import { useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { sameBot } from "../chat/bots/botMessage";
import { useNow } from "../factory/overview/useFactoryOverview";
import { BoundedScrollPane } from "../shared/BoundedScrollPane";
import { PanelHeader } from "../shared/PanelHeader";
import { Button, Icon, LoadingLabel, Mascot, SegmentedControl } from "../ui";
import { BotDrawer, type Drawer } from "./BotDrawer";
import type { BotTask } from "./botHomeModel";
import { BotOverview } from "./BotOverview";
import { BotScope } from "./BotScope";
import { History } from "./TaskList";
import type { TaskFilter } from "./taskFilters";
import { useBotHomeData } from "./useBotHomeData";
import styles from "./BotHome.module.css";

export function BotHomePage() {
  const { t } = useTranslation("botHome");
  const { t: common } = useTranslation("common");
  const { t: chat } = useTranslation("chat");
  const { t: factory } = useTranslation("factoryOverview");
  const { tasks, refresh, failedWorkspaceIds, loading } = useBotHomeData();
  const repositories = useAppStore((s) => s.repositories);
  const projects = useMemo(() => new Map(repositories.filter((r) => !r.remote_connection_id).map((r) => [r.id, r.name])), [repositories]);
  const [repo, setRepo] = useState("");
  const project = projects.has(repo) ? repo : "";
  const [handle, setHandle] = useState("");
  const [filter, setFilter] = useState<TaskFilter | null>(null);
  const [drawer, setDrawer] = useState<Drawer | null>(null);
  const [revision, setRevision] = useState(0);
  const pane = useRef<HTMLDivElement>(null);
  const now = useNow(true, 10_000);
  const midnight = new Date(now).setHours(0, 0, 0, 0);
  const selected = tasks.filter((task) => (!project || task.workspace.repository_id === project)
    && (!handle || task.agents.some((agent) => sameBot(agent.bot, handle))));
  const active = selected.filter((task) => !task.run.ended_at);
  const show = (next: TaskFilter | null) => {
    setFilter(next);
    if (pane.current) pane.current.scrollTop = 0;
  };
  const reload = () => { refresh(); setRevision((r) => r + 1); };
  const list = {
    tasks: selected, projects, now, midnight,
    open: (task: BotTask) => setDrawer({ type: "task", id: task.run.id }),
  };
  return (
    <div className={styles.home}>
      <PanelHeader left={projects.get(project) ?? t("allBots")} right={
        <>
          <Button size="sm" variant="ghost" onClick={reload} disabled={loading} aria-label={common("repo_refresh")} title={common("repo_refresh")}><Icon name="refresh" /></Button>
          <Button size="sm" variant="ghost" onClick={() => useAppStore.getState().openSettings("bots")} aria-label={t("manage")} title={t("manage")}><Icon name="settings" /></Button>
        </>
      } />
      <div className={styles.layout}>
        <BotScope tasks={tasks} projects={projects} handle={handle} project={project} revision={revision}
          changeHandle={(id) => { setHandle(id); show(filter); }} changeProject={(id) => { setRepo(id); show(filter); }} />
        <BoundedScrollPane className={styles.main} ref={pane}>
          <div className={styles.content}>
            <div className={styles.heading}>
              <Mascot size={48} pose={active.some((x) => x.state === "working") ? "working" : "idle"} />
              <div className={styles.headingText}>
                <h1>{t("title")}</h1>
                {loading ? <LoadingLabel /> : <span>{t("open", { count: active.length })} · {t("total", { count: selected.length })}</span>}
              </div>
              <SegmentedControl<"overview" | "all"> aria-label={t("title")} value={filter ? "all" : "overview"}
                onChange={(v) => show(v === "overview" ? null : "all")}
                options={[{ value: "overview", label: factory("title") }, { value: "all", label: t("allTasks") }]} />
              <Button variant="primary" icon={<Icon name="add" size={14} />} onClick={() => setDrawer({ type: "assign", source: null })}>
                {chat("bot_task_new")}
              </Button>
            </div>
            {failedWorkspaceIds.length > 0 && <div className={styles.warning} role="alert">
              {t("incomplete", { count: failedWorkspaceIds.length })} <Button size="sm" onClick={reload} disabled={loading}>{factory("retry")}</Button>
            </div>}
            {loading && !tasks.length ? null : filter
              ? <History {...list} filter={filter} change={setFilter} />
              : !selected.length
                ? <div className={styles.empty}><Mascot size={48} pose="idle" />{t(handle || project ? "noMatches" : "empty")}</div>
                : <BotOverview {...list} show={show} revision={revision} loading={loading} />}
          </div>
        </BoundedScrollPane>
      </div>
      {drawer && <BotDrawer drawer={drawer} change={setDrawer} project={project} handle={handle} refresh={reload}
        task={drawer.type === "task" ? tasks.find((task) => task.run.id === drawer.id) : undefined} />}
    </div>
  );
}
