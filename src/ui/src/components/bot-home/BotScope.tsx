import { useEffect, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { listBots } from "../../services/tauri/bots";
import type { BotPicture, ListedBot } from "../../types/bots";
import { sameBot } from "../chat/bots/botMessage";
import { botName, botPicture } from "../chat/bots/botRunModel";
import { BotPictureView } from "../settings/bots/BotPictureView";
import { BoundedScrollPane } from "../shared/BoundedScrollPane";
import { Icon } from "../ui";
import type { BotTask } from "./botHomeModel";
import styles from "./BotHome.module.css";

interface Option {
  id: string;
  name: string;
  icon: ReactNode;
  count: number;
}

function Scope({ title, options, value, change }: {
  title: string;
  options: Option[];
  value: string;
  change: (id: string) => void;
}) {
  return (
    <div className={styles.scope}>
      <select className={styles.compact} aria-label={title} value={value} onChange={(e) => change(e.target.value)}>
        {options.map(({ id, name }) => <option key={id} value={id}>{name}</option>)}
      </select>
      <div className={styles.expanded} role="group" aria-label={title}>
        <h2>{title}</h2>
        {options.map(({ id, name, icon, count }) => (
          <button key={id} type="button" aria-pressed={value === id} onClick={() => change(id)} title={name}>
            {icon}<span className={styles.clip}>{name}</span><span className={styles.number}>{count}</span>
          </button>
        ))}
      </div>
    </div>
  );
}

export interface ScopeProps {
  tasks: BotTask[];
  projects: Map<string, string>;
  project: string;
  handle: string;
  changeProject: (project: string) => void;
  changeHandle: (handle: string) => void;
  revision: number;
}

export function BotScope({ tasks, projects, project, handle, changeProject, changeHandle, revision }: ScopeProps) {
  const { t } = useTranslation("botHome");
  const { t: sidebar } = useTranslation("sidebar");
  const [list, setList] = useState<{ project: string; bots: ListedBot[]; failed: boolean }>();
  useEffect(() => {
    let current = true;
    void listBots(project || null).then(
      ({ bots, repository_problem }) => {
        if (current) setList({ project, bots, failed: !!repository_problem });
      },
      () => { if (current) setList({ project, bots: [], failed: true }); },
    );
    return () => { current = false; };
  }, [project, revision]);

  // A removed or renamed bot still owns its history. Group by handle across projects.
  const bots = new Map<string, { name: string; picture: BotPicture | null }>();
  if (list?.project === project) {
    for (const { bot, shadowed_by } of list.bots) {
      if (bot && !shadowed_by) bots.set(bot.handle.toLowerCase(), bot);
    }
  }
  const byBot = new Map<string, number>();
  const byProject = new Map<string, number>();
  let botTotal = 0;
  let projectTotal = 0;
  for (const task of tasks) {
    const id = task.workspace.repository_id;
    if (!handle || task.agents.some((agent) => sameBot(agent.bot, handle))) {
      byProject.set(id, (byProject.get(id) ?? 0) + 1);
      projectTotal++;
    }
    if (project && project !== id) continue;
    botTotal++;
    for (const agent of task.agents) {
      const key = agent.bot.toLowerCase();
      if (!bots.has(key)) bots.set(key, { name: botName(agent), picture: botPicture(agent) });
      byBot.set(key, (byBot.get(key) ?? 0) + 1);
    }
  }
  if (handle && !bots.has(handle)) bots.set(handle, { name: handle, picture: null });

  return (
    <BoundedScrollPane className={styles.rail}>
      <Scope title={sidebar("nav_bots")} value={handle} change={changeHandle} options={[
        { id: "", name: t("allBots"), icon: <Icon name="dashboard" />, count: botTotal },
        ...Array.from(bots, ([id, bot]) => ({
          id, name: bot.name || id, icon: <BotPictureView picture={bot.picture} />, count: byBot.get(id) ?? 0,
        })),
      ]} />
      <Scope title={sidebar("view_projects")} value={project} change={changeProject} options={[
        { id: "", name: sidebar("view_all_projects"), icon: <Icon name="layers" />, count: projectTotal },
        ...Array.from(projects, ([id, name]) => ({
          id, name, icon: <Icon name="repository" />, count: byProject.get(id) ?? 0,
        })),
      ]} />
      {list?.project === project && list.failed && <p role="alert">{t("rosterError")}</p>}
    </BoundedScrollPane>
  );
}
