import { useRef, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { createChatSession } from "../../services/tauri/chatSessions";
import { startBotRun } from "../../services/tauri/workflowRuns";
import { useAppStore } from "../../stores/useAppStore";
import type { WorkflowRunDetail } from "../../types/workflowRuns";
import { factoryErrorMessage } from "../../utils/factoryError";
import { revealInvisible } from "../../utils/revealInvisible";
import { answerForChat } from "../chat/bots/botAnswer";
import { botName, currentAgents } from "../chat/bots/botRunModel";
import { parseMessageRefs } from "../chat/documents/composerRefs";
import { sameBot } from "../chat/bots/botMessage";
import { botStartErrorText } from "../chat/bots/sendToBots";
import { refreshWorkflowRun } from "../chat/bots/workflowRunsLoader";
import { Button, Icon, LoadingLabel, Switch } from "../ui";
import { canAssign, useTaskTargets } from "./useTaskTargets";
import styles from "./BotTaskForm.module.css";

interface BotTaskFormProps {
  source: WorkflowRunDetail | null;
  initialRepositoryId: string | null;
  initialHandle: string | null;
  onCancel: () => void;
  onStarted: (workspaceId: string, runId: string) => void;
  onBusyChange?: (busy: boolean) => void;
}

export function BotTaskForm({
  source, initialRepositoryId, initialHandle, onCancel, onStarted, onBusyChange,
}: BotTaskFormProps) {
  const { t } = useTranslation("chat");
  const { t: settings } = useTranslation("settings");
  const { t: common } = useTranslation("common");
  const workspaces = useAppStore((s) => s.workspaces).filter(canAssign);
  const repos = useAppStore((s) => s.repositories);
  const [workspaceId, setWorkspaceId] = useState(() => {
    if (source) return source.workspace_id;
    const candidates = workspaces.filter((w) => !initialRepositoryId || initialRepositoryId === w.repository_id);
    const active = useAppStore.getState().selectedWorkspaceId;
    return candidates.find((w) => w.id === active)?.id ?? (candidates.length === 1 ? candidates[0].id : "");
  });
  const workspace = workspaces.find((w) => w.id === workspaceId);
  const { targets, retry, addChat } = useTaskTargets(workspace);
  const [target, setTarget] = useState<string | null>(null);
  const [handle, setHandle] = useState(initialHandle ?? "");
  const [message, setMessage] = useState("");
  // Freeze the snapshot while the owner reviews it, even if another bot answers.
  const [quote, setQuote] = useState(() => source ? answerForChat(source, t) : "");
  const question = source?.message ? revealInvisible(parseMessageRefs(source.message).text.trim()) : "";
  const [include, setInclude] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const locked = useRef(false);
  const selected = useAppStore((s) => s.selectedSessionIdByWorkspaceId[workspaceId]);
  const preferred = source?.origin_session_id ?? selected;
  const chats = targets?.chats ?? [];
  const chat = target === null
    ? chats.find((s) => s.id === preferred) ?? (chats.length === 1 ? chats[0] : undefined)
    : chats.find((s) => s.id === target);
  const chosen = targets?.bots.find((b) => sameBot(b.bot.handle, handle));
  const ready = workspace && chat && chosen && message.trim() && (!include || quote.trim());

  function lock(value: boolean) {
    locked.current = value;
    setBusy(value);
    onBusyChange?.(value);
  }

  // Creating a tab is always a separate, explicit action. A rejected bot
  // launch can then be retried without silently opening another new tab.
  async function createChat() {
    if (!workspace || locked.current) return;
    lock(true);
    setError(null);
    try {
      const added = await createChatSession(workspace.id);
      useAppStore.getState().addChatSession(added);
      addChat(added);
      setTarget(added.id);
    } catch (err) {
      setError(factoryErrorMessage(err));
    } finally {
      lock(false);
    }
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!ready || !workspace || !chat || !chosen || locked.current) return;
    lock(true);
    // A refresh after rejection must never redirect the next attempt to a different chat.
    setTarget(chat.id);
    setError(null);
    let runId: string;
    try {
      const started = await startBotRun({
        workspace_id: workspace.id,
        chat_session_id: chat.id,
        chat_message_id: null,
        handles: [chosen.bot.handle],
        message: message.trim(),
        quote: include ? quote.trim() : null,
      });
      runId = started.run_id;
    } catch (err) {
      setError(botStartErrorText(err));
      lock(false);
      retry();
      return;
    }
    // The run is durable now. Never treat a failed read as a failed start.
    void refreshWorkflowRun(runId);
    onBusyChange?.(false);
    onStarted(workspace.id, runId);
  }

  return (
    <form className={styles.form} onSubmit={(e) => void submit(e)}>
      <h2>{t(source ? "bot_task_follow_up" : "bot_task_new")}</h2>
      <p className={styles.hint}>{t("bot_task_note")}</p>
      {source && (
        <div className={styles.source}>
          {question && <p dir="auto">{question}</p>}
          <bdi className={styles.hint}>{currentAgents(source).map((a) => revealInvisible(botName(a))).join(", ")}</bdi>
        </div>
      )}
      <label className={styles.field}>
        {t("bot_task_workspace")}
        <select
          value={workspace?.id ?? ""}
          disabled={!!source || busy || !workspaces.length}
          onChange={(e) => {
            setWorkspaceId(e.target.value);
            setTarget(null);
            const next = workspaces.find((w) => w.id === e.target.value);
            setHandle(next?.repository_id === initialRepositoryId ? initialHandle ?? "" : "");
            setError(null);
          }}
        >
          <option value="" disabled>{t("bot_task_pick_workspace")}</option>
          {workspaces.map((w) => (
            <option key={w.id} value={w.id}>
              {revealInvisible(repos.find((r) => r.id === w.repository_id)?.name ?? w.repository_id)}
              {" · "}{revealInvisible(w.name)} · {revealInvisible(w.branch_name)}
            </option>
          ))}
        </select>
      </label>
      {(!workspaces.length || (!!workspaceId && !workspace)) && <p role="alert">{t("bot_task_no_workspace")}</p>}
      {workspace?.sleeping && <p className={styles.hint}>{t("bot_task_wake")}</p>}
      {workspace && !targets && <LoadingLabel />}
      {targets && targets.error !== null && (
        <div className={styles.problem} role="alert">
          {t("bot_task_load_error", { message: targets.error })}
          <Button size="sm" onClick={retry}>{common("retry")}</Button>
        </div>
      )}
      {targets && targets.error === null && (
        <>
          <div className={styles.chat}>
            <label className={styles.field}>
              {t("bot_task_chat")}
              <select value={chat?.id ?? ""} onChange={(e) => setTarget(e.target.value)} disabled={busy || !chats.length}>
                <option value="" disabled>{t("bot_task_pick_chat")}</option>
                {chats.map((s, i) => <option key={s.id} value={s.id}>{i + 1} · {revealInvisible(s.name)}</option>)}
              </select>
            </label>
            <Button icon={<Icon name="add" size={14} />} disabled={busy} onClick={() => void createChat()}>
              {t("new_chat_menu_aria")}
            </Button>
          </div>
          <label className={styles.field}>
            {t("bot_task_assignee")}
            <select value={chosen?.bot.handle ?? ""} onChange={(e) => setHandle(e.target.value)} disabled={busy || !targets.bots.length}>
              <option value="" disabled>{t("bot_task_pick_bot")}</option>
              {targets.bots.map(({ bot }) => (
                <option key={bot.handle} value={bot.handle}>{revealInvisible(bot.name || bot.handle)} · @{bot.handle}</option>
              ))}
            </select>
          </label>
          {!targets.bots.length && <p role="alert">{t("bot_task_no_bots")}</p>}
          {chosen && (
            <div className={styles.access}>
              <strong>{settings(`bots_access_${chosen.access}`)}</strong>
              {" · "}{settings(`bots_group_${chosen.source}`)}
              <p className={styles.hint}>{settings(`bots_access_${chosen.access}_desc`)}</p>
            </div>
          )}
        </>
      )}
      {source && (
        <>
          <div className={styles.toggle}>
            <span>{t("bot_task_include")}</span>
            <Switch label={t("bot_task_include")} checked={include} onChange={setInclude} disabled={busy} />
          </div>
          {include && (
            <label className={styles.field}>
              {t("bot_task_quote")}
              <textarea rows={7} value={quote} onChange={(e) => setQuote(e.target.value)} disabled={busy} />
            </label>
          )}
        </>
      )}
      <label className={styles.field}>
        {t("bot_task_instructions")}
        <textarea value={message} rows={5} onChange={(e) => setMessage(e.target.value)} disabled={busy} />
      </label>
      {error && <p className={styles.problem} role="alert">{error}</p>}
      <div className={styles.actions}>
        <Button variant="ghost" disabled={busy} onClick={onCancel}>{common("cancel")}</Button>
        <Button type="submit" variant="primary" icon={<Icon name="play" size={14} />} disabled={busy || !ready}>
          {busy ? <LoadingLabel /> : t("bot_task_start")}
        </Button>
      </div>
    </form>
  );
}
