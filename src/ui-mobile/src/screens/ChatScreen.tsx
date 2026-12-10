import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Chip, Composer, NavBar, StatusGlyph, PillButton, PillRow, BottomSheet, SendButton, TextInputRow } from "../design";
import {
  FEATURE,
  USAGE_FEATURE,
  RpcFailure,
  newMessageId,
  toRpcError,
  useCan,
  useConnectionStatus,
  useFeatureGate,
  useLinkUps,
  useMobileClient,
  useSession,
  type ChatSnapshot,
} from "../client";
import { modelChoices, type ModelChoice } from "../client/claudeModels";
import { recallSession, rememberSession, type SessionModel, type SessionSettings } from "../chat/sessionSettings";
import { hostSettingsOf, newReport, type HostSettings } from "../chat/turnSettings";
import { asRecord, str } from "../client/decode";
import { TimelineList } from "../chat/ChatParts";
import { allowOnceOptionId, pendingFromPrompt, pendingFromSnapshot, planOf, questionsOf, targetOf, type PendingControl } from "../chat/pending";
import { applyStreamEvent, EMPTY_TURN, type LiveTurn } from "../chat/stream";
import { buildTimeline, liveItems, persistedToolIds } from "../chat/timeline";
import { ChoiceList } from "../components/ChoiceList";
import { NeedsYouCard, usePromptAccess, type PromptView } from "../components/NeedsYouCard";
import { QuestionSheet } from "../components/QuestionSheet";
import { ConnectionBanner } from "../shell/ConnectionBanner";
import { Notice } from "../shell/Notice";
import { Screen } from "../shell/Screen";
import { AGENT_STREAM_EVENT, listenForConnection, PERMISSION_PROMPT_EVENT } from "../services/events";
import type { ActiveConnection } from "../types";
import styles from "./ChatScreen.module.css";

export interface ChatScreenProps {
  machine: ActiveConnection;
  chatSessionId: string;
  workspaceId: string;
  title: string | null;
  onBack: () => void;
  onReviewPlan: (toolUseId: string) => void;
  onPairAgain: () => void;
}

interface Optimistic {
  id: string;
  text: string;
}

interface Header {
  workspace: string | null;
  branch: string | null;
  additions: number | null;
  deletions: number | null;
}

const MINUS = "−";
/** Taps on Stop this soon after it replaced Send are ignored. */
const STOP_GUARD_MS = 600;
/**
 * How long a send waits to re-read the session's plan mode and model from the
 * host. A slower or failed read sends with what the chips show.
 */
export const SETTINGS_REREAD_MS = 1500;

/** `promise`'s value, or `null` when it fails or takes longer than `ms`. */
function withinMs<T>(promise: Promise<T>, ms: number): Promise<T | null> {
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(null), ms);
    promise.then(
      (v) => {
        clearTimeout(timer);
        resolve(v);
      },
      () => {
        clearTimeout(timer);
        resolve(null);
      },
    );
  });
}

/** `option_id` for Allow once, when the host offers allow-once and allow-always (see `allowOnceOptionId`). */
function optionIdParam(input: Parameters<typeof allowOnceOptionId>[0]): { option_id?: string } {
  const id = allowOnceOptionId(input);
  return id === null ? {} : { option_id: id };
}

function isRunning(snapshot: ChatSnapshot): boolean {
  const status = asRecord(snapshot.session)?.agent_status;
  return status === "Running" || status === "Compacting";
}

/**
 * One chat: the header with branch and churn, the conversation with each tool
 * call on one line and subagents in one card, the agent's pending question,
 * plan or permission prompt, and the composer (Send becomes Stop while an agent
 * runs). Opening, and every reconnect, reads `get_chat_snapshot`, which
 * replaces what was on screen: messages are keyed by id, prompts by tool use.
 */
export function ChatScreen({ machine, chatSessionId, workspaceId, title, onBack, onReviewPlan, onPairAgain }: ChatScreenProps) {
  const { t } = useTranslation("chat");
  const client = useMobileClient();
  const session = useSession(machine.id);
  const status = useConnectionStatus(machine.id);
  const chatGate = useFeatureGate(machine.id, FEATURE.chat);
  const canSend = useCan(machine.id, FEATURE.chat, "send_chat_message");
  const canStop = useCan(machine.id, FEATURE.chat, "stop_agent");
  const access = usePromptAccess(machine.id, FEATURE.chat);
  const modelsGate = useFeatureGate(machine.id, USAGE_FEATURE.modelList);
  const linkUps = useLinkUps(machine.id);
  const connected = status?.state === "connected";

  const [snapshot, setSnapshot] = useState<ChatSnapshot | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [header, setHeader] = useState<Header | null>(null);
  const [live, setLive] = useState<LiveTurn>(EMPTY_TURN);
  const [running, setRunning] = useState(false);
  const [optimistic, setOptimistic] = useState<Optimistic[]>([]);
  const [prompts, setPrompts] = useState<PendingControl[]>([]);
  const [answering, setAnswering] = useState<ReadonlySet<string>>(new Set());
  const [sheet, setSheet] = useState<PendingControl | null>(null);
  const [text, setText] = useState("");
  // What this phone last sent the session with (the host reports neither; see `chat/sessionSettings.ts`).
  // A session it knows nothing about shows what the host applies to a message without them: plan off, default model.
  const [planMode, setPlanMode] = useState<boolean>(() => recallSession(machine.id, chatSessionId).plan ?? false);
  const [models, setModels] = useState<ModelChoice[]>([]);
  const [remembered, setModel] = useState<SessionModel | null>(() => recallSession(machine.id, chatSessionId).model ?? null);
  // A remembered model the host no longer lists is shown, and sent, as the default; one the host reported is kept.
  const model =
    remembered && (remembered.reported || models.length === 0 || models.some((m) => m.id === `${remembered.backend_id}/${remembered.model}`))
      ? remembered
      : null;
  const modelLabel = model ? (models.find((m) => m.id === `${model.backend_id}/${model.model}`)?.label ?? model.label) : null;
  const [modelSheet, setModelSheet] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const scroller = useRef<HTMLElement | null>(null);

  // The host's last report of the session's plan mode and model (`chat/turnSettings.ts`).
  const lastReport = useRef<HostSettings | null>(null);
  /** Take a new host report into the chips and the remembered settings; returns what changed. */
  const takeReport = useCallback(
    (snap: unknown): HostSettings | null => {
      const report = hostSettingsOf(snap);
      const change = newReport(report, lastReport.current, recallSession(machine.id, chatSessionId));
      if (report) lastReport.current = report;
      if (!change) return null;
      const patch: SessionSettings = {};
      if (change.plan !== undefined) {
        patch.plan = change.plan;
        setPlanMode(change.plan);
      }
      if (change.model !== undefined) {
        patch.model = change.model;
        setModel(change.model);
      }
      rememberSession(machine.id, chatSessionId, patch);
      return change;
    },
    [machine.id, chatSessionId],
  );

  const applySnapshot = useCallback((snap: ChatSnapshot) => {
    takeReport(snap);
    setSnapshot(snap);
    setLoadError(null);
    setPrompts(pendingFromSnapshot(snap));
    const ids = new Set(snap.messages.map((m) => m.id));
    setOptimistic((prev) => prev.filter((o) => !ids.has(o.id)));
    const active = isRunning(snap);
    setRunning(active);
    // A finished turn's tools and text are persisted now; a running one's are still live.
    if (!active) setLive(EMPTY_TURN);
  }, [takeReport]);

  const fetchSnapshot = useCallback(async () => {
    try {
      applySnapshot(await session.rpc.call("get_chat_snapshot", { chat_session_id: chatSessionId, limit: 50 }));
    } catch (e) {
      // What is on screen stays; the first load shows the error.
      setLoadError(toRpcError(e).message);
    }
  }, [session, chatSessionId, applySnapshot]);

  // Open, and again after every reconnect (a resume): the snapshot is the truth.
  // Events missed while the link was down cannot be replayed, so the live
  // rows kept from before the drop (tools shown as running that have since
  // finished, a half-written draft) are dropped; what is still running shows
  // again from the next event.
  const seenLinkUps = useRef(linkUps);
  useEffect(() => {
    if (!connected) return;
    if (seenLinkUps.current !== linkUps) {
      seenLinkUps.current = linkUps;
      setLive(EMPTY_TURN);
    }
    void fetchSnapshot();
  }, [connected, linkUps, fetchSnapshot]);

  // A question answered elsewhere (seen on the next snapshot) closes its sheet.
  useEffect(() => {
    setSheet((open) => (open && !prompts.some((c) => c.toolUseId === open.toolUseId) ? null : open));
  }, [prompts]);

  // The live stream and prompts for this chat.
  useEffect(() => {
    let live_ = true;
    const unlisten: Array<() => void> = [];
    const keep = (p: Promise<() => void>) =>
      void p.then((u) => {
        if (live_) unlisten.push(u);
        else u();
      });
    keep(
      listenForConnection(client, AGENT_STREAM_EVENT, machine.id, (payload) => {
        const p = asRecord(payload);
        if (!p || str(p, "session_id") !== chatSessionId) return;
        setLive((prev) => applyStreamEvent(prev, p.event));
        if (applyStreamEvent(EMPTY_TURN, p.event).ended) {
          setRunning(false);
          void fetchSnapshot();
        } else {
          setRunning(true);
        }
      }),
    );
    keep(
      listenForConnection(client, PERMISSION_PROMPT_EVENT, machine.id, (payload) => {
        const prompt = pendingFromPrompt(payload);
        if (!prompt || prompt.chatSessionId !== chatSessionId) return;
        setPrompts((prev) => (prev.some((c) => c.toolUseId === prompt.control.toolUseId) ? prev : [...prev, prompt.control]));
      }),
    );
    return () => {
      live_ = false;
      for (const u of unlisten) u();
    };
  }, [client, machine.id, chatSessionId, fetchSnapshot]);

  // The header: workspace, branch and churn. Failing to read it only leaves it out.
  useEffect(() => {
    if (!connected) return;
    let alive = true;
    void (async () => {
      const next: Header = { workspace: null, branch: null, additions: null, deletions: null };
      try {
        const data = await session.rpc.call("load_initial_data", {});
        const ws = data.workspaces.find((w) => w.id === workspaceId);
        next.workspace = ws?.name ?? null;
        next.branch = ws?.branch_name ?? null;
      } catch {
        /* header stays without it */
      }
      try {
        const diff = await session.rpc.call("load_diff_files", { workspace_id: workspaceId });
        next.additions = diff.files.reduce((n, f) => n + (f.additions ?? 0), 0);
        next.deletions = diff.files.reduce((n, f) => n + (f.deletions ?? 0), 0);
      } catch {
        /* likewise */
      }
      if (alive) setHeader(next);
    })();
    return () => {
      alive = false;
    };
  }, [session, workspaceId, connected, linkUps]);

  useEffect(() => {
    if (modelsGate !== "supported" || !connected) return;
    let alive = true;
    session.rpc
      .call("list_models", {})
      .then((list) => alive && setModels(modelChoices(list)))
      .catch(() => undefined);
    return () => {
      alive = false;
    };
  }, [session, modelsGate, connected, linkUps]);

  const timeline = useMemo(() => (snapshot ? buildTimeline(snapshot) : []), [snapshot]);
  const liveRows = useMemo(() => liveItems(live.tools, persistedToolIds(timeline)), [live.tools, timeline]);
  const draft = live.text.trim();
  // The same text may already be persisted (a snapshot taken mid-turn).
  const draftPersisted = timeline.some((i) => i.kind === "message" && i.role === "assistant" && i.text.trim() === draft);

  useEffect(() => {
    const el = scroller.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [timeline, liveRows.length, live.text, optimistic.length, prompts.length]);

  // Send turns into Stop under the same thumb; for a moment after a send, Stop ignores taps.
  const stopArmedAt = useRef(0);
  const showStop = running && !text.trim();

  const submit = useCallback(async () => {
    const content = text.trim();
    if (!content || !connected || !canSend) return;
    const id = newMessageId();
    stopArmedAt.current = Date.now() + STOP_GUARD_MS;
    setFailure(null);
    setOptimistic((prev) => [...prev, { id, text: content }]);
    setText("");
    // Re-read the session's plan mode and model first: a choice made on the desktop since the
    // last report would otherwise be undone by this message. Meanwhile the chips keep what they
    // show; a read that fails or takes longer than SETTINGS_REREAD_MS sends with that.
    const fresh = await withinMs(session.rpc.call("get_chat_snapshot", { chat_session_id: chatSessionId, limit: 1 }), SETTINGS_REREAD_MS);
    const change = fresh ? takeReport(fresh) : null;
    const plan = change?.plan ?? planMode;
    const sendModel = change?.model !== undefined ? change.model : model;
    try {
      await session.rpc.call("send_chat_message", {
        chat_session_id: chatSessionId,
        content,
        message_id: id,
        permission_level: "full",
        ...(plan ? { plan_mode: true } : {}),
        ...(sendModel ? { model: sendModel.model, backend_id: sendModel.backend_id } : {}),
      });
      rememberSession(machine.id, chatSessionId, { plan, model: sendModel });
      stopArmedAt.current = Date.now() + STOP_GUARD_MS;
      setRunning(true);
    } catch (e) {
      setOptimistic((prev) => prev.filter((o) => o.id !== id));
      setText(content);
      setFailure(toRpcError(e).message);
    }
  }, [text, connected, canSend, session, machine.id, chatSessionId, planMode, model, takeReport]);

  const stop = useCallback(async () => {
    // A second tap of a double tap on Send lands on Stop: ignore it.
    if (Date.now() < stopArmedAt.current) return;
    setFailure(null);
    try {
      await session.rpc.call("stop_agent", { chat_session_id: chatSessionId });
      setRunning(false);
      void fetchSnapshot();
    } catch (e) {
      setFailure(toRpcError(e).message);
    }
  }, [session, chatSessionId, fetchSnapshot]);

  /** Answer a pending prompt directly (the chat is not going through the Inbox). Resolves to an error message, or `null`. */
  const respond = useCallback(
    async (control: PendingControl, send: () => Promise<unknown>): Promise<string | null> => {
      if (answering.has(control.toolUseId)) return null;
      setAnswering((prev) => new Set(prev).add(control.toolUseId));
      setFailure(null);
      try {
        await send();
        setPrompts((prev) => prev.filter((c) => c.toolUseId !== control.toolUseId));
        void session.inbox.refresh();
        return null;
      } catch (e) {
        const error = e instanceof RpcFailure ? e.error : toRpcError(e);
        if (error.kind === "no_longer_pending") {
          setPrompts((prev) => prev.filter((c) => c.toolUseId !== control.toolUseId));
          void session.inbox.refresh();
          return null;
        }
        setFailure(error.message);
        return error.message;
      } finally {
        setAnswering((prev) => {
          const next = new Set(prev);
          next.delete(control.toolUseId);
          return next;
        });
      }
    },
    [answering, session],
  );

  const ids = { chat_session_id: chatSessionId };
  const sessionName = str(asRecord(snapshot?.session) ?? {}, "name") || title || t("title_fallback");
  const subtitle = [
    header?.workspace,
    header?.branch,
    header?.additions != null && header.deletions != null ? `+${header.additions} ${MINUS}${header.deletions}` : null,
  ]
    .filter((p): p is string => Boolean(p))
    .join(" · ");

  const promptView = (c: PendingControl): PromptView => ({
    id: c.toolUseId,
    kind: c.kind,
    title: sessionName,
    repository: header?.workspace ?? null,
    body: c.kind === "question" ? (questionsOf(c.input)[0]?.question ?? null) : c.kind === "permission" ? targetOf(c.input) : null,
    toolName: c.kind === "permission" ? c.toolName : null,
    isCommand: c.kind === "permission" && c.toolName === "Bash",
    stepCount: c.kind === "plan" ? (planOf(c.input).match(/^\s{0,3}\d+[.)]\s/gm)?.length ?? null) : null,
    waitingSince: null,
  });

  let body;
  if (chatGate === "unsupported") {
    body = <Notice glyph="sleeping" title={t("unsupported_title")} body={t("unsupported_body", { name: machine.name })} />;
  } else if (!snapshot) {
    body = loadError ? (
      <Notice
        glyph="stopped"
        title={t("error_title")}
        body={loadError}
        actions={
          <PillRow>
            <PillButton label={t("retry")} onPress={() => void fetchSnapshot()} />
          </PillRow>
        }
      />
    ) : !connected && status?.state !== "connecting" && status?.state !== "auth_failed" ? (
      <Notice
        glyph="sleeping"
        title={t("offline_title")}
        body={t("offline_body", { name: machine.name })}
        actions={
          <PillRow>
            <PillButton label={t("offline_retry")} onPress={() => void client.command("resume_connections").catch(() => undefined)} />
          </PillRow>
        }
      />
    ) : (
      <Notice glyph="idle" title={t("loading_title")} body={t("loading_body")} />
    );
  } else {
    body = (
      <>
        <TimelineList items={timeline} />
        {optimistic.map((o) => (
          <TimelineList key={o.id} items={[{ kind: "message", id: o.id, role: "user", text: o.text }]} />
        ))}
        <TimelineList items={liveRows} />
        {draft && !draftPersisted ? <TimelineList items={[{ kind: "message", id: "draft", role: "assistant", text: live.text }]} /> : null}
        {running && !draft ? <p className={styles.working}>{t("working")}</p> : null}
        {prompts.map((c) => (
          <NeedsYouCard
            key={c.toolUseId}
            prompt={promptView(c)}
            canAct={access[c.kind]}
            busy={answering.has(c.toolUseId) || !connected}
            onAnswer={() => setSheet(c)}
            onReviewPlan={() => onReviewPlan(c.toolUseId)}
            onApprove={() =>
              void respond(c, async () => {
                await session.rpc.call("submit_plan_approval", { ...ids, tool_use_id: c.toolUseId, approved: true });
                // An approved plan leaves plan mode: the next message must not put the agent back in it.
                setPlanMode(false);
                rememberSession(machine.id, chatSessionId, { plan: false });
              })
            }
            onDeny={() =>
              void respond(c, () =>
                session.rpc.call("submit_agent_approval", { ...ids, tool_use_id: c.toolUseId, approved: false }),
              )
            }
            onAllow={() =>
              void respond(c, () =>
                session.rpc.call("submit_agent_approval", {
                  ...ids,
                  tool_use_id: c.toolUseId,
                  approved: true,
                  ...optionIdParam(c.input),
                }),
              )
            }
          />
        ))}
        {failure ? (
          <div role="alert" className={styles.failure}>
            <Chip variant="bad" icon="warning">
              {t("action_failed")}
            </Chip>
            <span>{failure}</span>
          </div>
        ) : null}
      </>
    );
  }

  const sendDisabled = !connected || !canSend || (!running && !text.trim());

  return (
    <Screen
      contentRef={scroller}
      header={
        <NavBar
          variant="compact"
          title={sessionName}
          subtitle={subtitle || undefined}
          onBack={onBack}
          trailing={
            running ? <StatusGlyph state="running" size="sm" label={t("running_state")} /> : prompts.length > 0 ? <StatusGlyph state="needs-you" size="sm" /> : null
          }
        />
      }
      footer={
        <Composer>
          <PillRow>
            <PillButton
              label={planMode ? t("plan_on") : t("plan_off")}
              variant="ghost"
              onPress={() => setPlanMode((v) => !v)}
            />
            {modelsGate === "supported" ? (
              <PillButton label={modelLabel ?? t("model_default")} variant="ghost" onPress={() => setModelSheet(true)} />
            ) : null}
          </PillRow>
          <TextInputRow
            label={t("message_label")}
            placeholder={t("message_placeholder")}
            value={text}
            onChange={setText}
            onSubmit={() => void submit()}
            disabled={!connected || !canSend}
            trailing={
              showStop ? (
                <SendButton mode="stop" label={t("stop")} disabled={!connected || !canStop} onPress={() => void stop()} />
              ) : (
                <SendButton mode="send" label={t("send")} disabled={sendDisabled} onPress={() => void submit()} />
              )
            }
          />
        </Composer>
      }
    >
      <ConnectionBanner connectionId={machine.id} name={machine.name} onPairAgain={onPairAgain} />
      {body}
      {sheet ? (
        <QuestionSheet
          open
          questions={questionsOf(sheet.input)}
          onClose={() => setSheet(null)}
          onSubmit={async (answers) => {
            const failed = await respond(sheet, () =>
              session.rpc.call("submit_agent_answer", { ...ids, tool_use_id: sheet.toolUseId, answers }),
            );
            if (failed === null) setSheet(null);
            return failed;
          }}
        />
      ) : null}
      <BottomSheet open={modelSheet} onClose={() => setModelSheet(false)} label={t("model_sheet")}>
        <h2 className={styles.sheetTitle}>{t("model_sheet")}</h2>
        <ChoiceList
          label={t("model_sheet")}
          choices={[
            { id: "", label: t("model_default") },
            ...models.map((m) => ({ id: m.id, label: m.label })),
          ]}
          selected={new Set([model ? `${model.backend_id}/${model.model}` : ""])}
          onToggle={(id) => {
            const picked = models.find((m) => m.id === id);
            setModel(picked ? { backend_id: picked.backend_id, model: picked.model, label: picked.label } : null);
            setModelSheet(false);
          }}
        />
      </BottomSheet>
    </Screen>
  );
}
