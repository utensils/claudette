import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { listChatSessions } from "../../services/tauri/chatSessions";
import { useAppStore } from "../../stores/useAppStore";
import type { WorkflowRunDetail } from "../../types/workflowRuns";
import { BotRunCard } from "../chat/bots/BotRunCard";
import { storedTimeMs } from "../chat/proposalPlacement";
import { Button, Icon, LoadingLabel } from "../ui";
import { isBotWorkspace, type BotTask } from "./botHomeModel";
import { BotTaskForm } from "./BotTaskForm";
import { taskText } from "./taskFilters";
import styles from "./BotHome.module.css";

export type Drawer =
  | { type: "task"; id: string; started?: boolean }
  | { type: "assign"; source: WorkflowRunDetail | null };

interface Props {
  drawer: Drawer;
  change: (next: Drawer | null) => void;
  task?: BotTask;
  project: string;
  handle: string;
  refresh: () => void;
}

function Details({ task, followUp }: { task: BotTask; followUp: () => void }) {
  const { t, i18n } = useTranslation("botHome");
  const { t: chat } = useTranslation("chat");
  const { workspace, run } = task;
  const id = workspace.id;
  const origin = run.origin_session_id;
  const loaded = useAppStore((s) => s.sessionsLoadedByWorkspace[id]);
  const canOpen = useAppStore((s) => s.sessionsByWorkspace[id]?.some((x) => x.id === origin && x.status === "Active"));
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    if (loaded) return;
    let active = true;
    void listChatSessions(id).then((sessions) => {
      const state = useAppStore.getState();
      if (active && !state.sessionsLoadedByWorkspace[id] && state.workspaces.some((w) => w.id === id && isBotWorkspace(w))) {
        state.setSessionsForWorkspace(id, sessions);
      }
    }).catch(() => { if (active) setFailed(true); });
    return () => { active = false; };
  }, [id, loaded, attempt]);

  function open(sessionId: string) {
    const state = useAppStore.getState();
    if (!state.sessionsByWorkspace[id]?.some((s) => s.id === sessionId && s.status === "Active")) return;
    state.selectWorkspace(id);
    state.clearActiveFileTab(id);
    state.selectSession(id, sessionId);
  }

  return (
    <div className={styles.detail}>
      <h2>{taskText(task) || chat("bot_card_label")}</h2>
      <span className={styles.meta}>{workspace.name} · {workspace.branch_name} · {new Date(storedTimeMs(run.created_at)).toLocaleString(i18n.language)}</span>
      {run.quote && <details><summary>{chat("bot_task_quote")}</summary><p>{run.quote}</p></details>}
      <BotRunCard run={run} onOpenSession={open} />
      {failed && !loaded && (
        <div role="alert">{t("chatError")} <Button onClick={() => { setFailed(false); setAttempt(attempt + 1); }}>{t("retry", { ns: "factoryOverview" })}</Button></div>
      )}
      <div className={styles.actions}>
        {origin && canOpen && <Button onClick={() => open(origin)}>{t("origin")}</Button>}
        <Button variant={run.ended_at ? "primary" : "secondary"} onClick={followUp}>{chat("bot_task_follow_up")}</Button>
      </div>
    </div>
  );
}

export function BotDrawer({ drawer, change, task, project, handle, refresh }: Props) {
  const { t } = useTranslation("botHome");
  const { t: common } = useTranslation("common");
  const dialog = useRef<HTMLDialogElement>(null);
  const [busy, setBusy] = useState(false);
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    const element = dialog.current!;
    element.showModal();
    return () => element.close();
  }, []);
  useEffect(() => {
    if (dialog.current) dialog.current.scrollTop = 0;
  }, [drawer]);
  useEffect(() => {
    if (drawer.type !== "task" || !drawer.started || task) return;
    const timer = setTimeout(() => setSlow(true), 4000);
    return () => clearTimeout(timer);
  }, [drawer, task]);

  function close() {
    if (busy) return;
    change(drawer.type === "assign" && drawer.source ? { type: "task", id: drawer.source.id } : null);
  }

  return (
    <dialog className={styles.drawer} ref={dialog} aria-label={t("title")}
      onCancel={(e) => { e.preventDefault(); close(); }}
      onClick={(e) => { if (e.target === e.currentTarget && e.clientX < e.currentTarget.getBoundingClientRect().left) close(); }}>
      <div className={styles.drawerTop}>
        <span>{t("title")}</span>
        <Button variant="ghost" disabled={busy} onClick={close} aria-label={common("close")}><Icon name="close" /></Button>
      </div>
      {drawer.type === "assign"
        ? <BotTaskForm key={drawer.source?.id} source={drawer.source} initialRepositoryId={project || null}
            initialHandle={drawer.source ? null : handle || null} onBusyChange={setBusy} onCancel={close}
            onStarted={(_, id) => { setSlow(false); change({ type: "task", id, started: true }); }} />
        : task
          ? <Details key={task.run.id} task={task} followUp={() => change({ type: "assign", source: task.run })} />
          : drawer.started && !slow
            ? <LoadingLabel />
            : <p role="status">{t(drawer.started ? "started" : "gone")} <Button onClick={refresh}>{common("repo_refresh")}</Button></p>}
    </dialog>
  );
}
