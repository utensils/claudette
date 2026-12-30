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
import { recallSession, rememberSession, type SessionSettings } from "../chat/sessionSettings";
import {
  clearSentTaps,
  hostSettingsOf,
  inOrder,
  listedIn,
  rereadReport,
  resolveTurnSettings,
  sendParams,
  type HostSettings,
  type Tapped,
} from "../chat/turnSettings";
import { asRecord, str } from "../client/decode";
import { TimelineList } from "../chat/ChatParts";
import { acpOptionsOf, allowOnceOptionId, lastingOptions, pendingFromPrompt, pendingFromSnapshot, planOf, questionsOf, requestOf, type PendingControl } from "../chat/pending";
import { applyStreamEvent, EMPTY_TURN, type LiveTurn } from "../chat/stream";
import { buildTimeline, liveItems, persistedToolIds } from "../chat/timeline";
import { ChoiceList } from "../components/ChoiceList";
import { NeedsYouCard, usePromptAccess, type PromptView } from "../components/NeedsYouCard";
import { QuestionSheet } from "../components/QuestionSheet";
import { ConnectionBanner } from "../shell/ConnectionBanner";
import { Notice } from "../shell/Notice";
import { Screen } from "../shell/Screen";
import { AGENT_STREAM_EVENT, listenForConnection, PERMISSION_PROMPT_EVENT, PROMPT_RESOLVED_EVENT } from "../services/events";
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

/** `option_id` for the option chosen by name, or for Allow once (see `allowOnceOptionId`). */
function optionIdParam(input: PendingControl["input"], chosen: string | undefined): { option_id?: string } {
  const id = chosen ?? allowOnceOptionId(acpOptionsOf(input));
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
  // The session's plan mode and model, per field (`chat/turnSettings.ts`): a chip the user tapped
  // since the last send, else the host's report, else what this phone remembers, else off/default.
  // The chips and every send read `resolveTurnSettings`, so what is shown is what is sent.
  const [models, setModels] = useState<ModelChoice[]>([]);
  const [reported, setReported] = useState<HostSettings | null>(null);
  const [tapped, setTapped] = useState<Tapped>({});
  // Mirrors for `submit`, which reads them after an await (never from its closure).
  const reportedRef = useRef<HostSettings | null>(null);
  const tappedRef = useRef<Tapped>({});
  const modelsRef = useRef<ModelChoice[]>([]);
  modelsRef.current = models;
  const takeReport = useCallback(
    (report: HostSettings | null) => {
      reportedRef.current = report;
      setReported(report);
      // Remember what the host reported, so a later host that knows nothing (restarted) is not
      // answered with an older remembered value (a plan since approved on the desktop).
      if (report) {
        const patch: SessionSettings = {};
        if (report.plan !== undefined) patch.plan = report.plan;
        if (report.model !== undefined) patch.model = report.model;
        rememberSession(machine.id, chatSessionId, patch);
      }
    },
    [machine.id, chatSessionId],
  );
  const tap = useCallback((patch: Tapped) => {
    tappedRef.current = { ...tappedRef.current, ...patch };
    setTapped(tappedRef.current);
  }, []);
  const resolveNow = useCallback(
    (list: ModelChoice[], rep: HostSettings | null, tp: Tapped) =>
      resolveTurnSettings({
        tapped: tp,
        reported: rep,
        remembered: recallSession(machine.id, chatSessionId),
        // A remembered model the host no longer lists is shown, and sent, as the default.
        isListed: listedIn(list),
      }),
    [machine.id, chatSessionId],
  );
  const { plan: planMode, model } = resolveNow(models, reported, tapped);
  const modelLabel = model ? (models.find((m) => m.id === `${model.backend_id}/${model.model}`)?.label ?? model.label) : null;
  const [modelSheet, setModelSheet] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const scroller = useRef<HTMLElement | null>(null);

  const applySnapshot = useCallback((snap: ChatSnapshot) => {
    takeReport(hostSettingsOf(snap));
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
    // Answered on the desktop, by another phone or by the CLI: its card goes.
    keep(
      listenForConnection(client, PROMPT_RESOLVED_EVENT, machine.id, (payload) => {
        const p = asRecord(payload);
        if (!p || str(p, "chat_session_id") !== chatSessionId) return;
        const toolUseId = str(p, "tool_use_id");
        setPrompts((prev) => prev.filter((c) => c.toolUseId !== toolUseId));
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
    // One send at a time per chat, in tap order: a second message waits for the first.
    await inOrder(`${machine.id}\u0000${chatSessionId}`, async () => {
      // Re-read the session's settings first: a choice made on the desktop since the last report
      // would otherwise be undone by this message. Meanwhile the chips keep what they show; a read
      // that fails or takes longer than SETTINGS_REREAD_MS sends with that.
      const fresh = await rereadReport(() => session.rpc.call("get_chat_snapshot", { chat_session_id: chatSessionId, limit: 1 }));
      if (fresh !== undefined) takeReport(fresh);
      // Decided now, from current state: the chips show the same.
      const sent = resolveNow(modelsRef.current, reportedRef.current, tappedRef.current);
      const tappedAtSend = tappedRef.current;
      try {
        await session.rpc.call("send_chat_message", {
          chat_session_id: chatSessionId,
          content,
          message_id: id,
          permission_level: "full",
          ...sendParams(sent),
        });
        rememberSession(machine.id, chatSessionId, sent);
        // A host that reports now runs the session with what was sent; show that until its next report.
        if (reportedRef.current) takeReport({ plan: sent.plan, model: sent.model });
        // The taps are sent; a field tapped during the send stays for the next message.
        tappedRef.current = clearSentTaps(tappedRef.current, tappedAtSend);
        setTapped(tappedRef.current);
        stopArmedAt.current = Date.now() + STOP_GUARD_MS;
        setRunning(true);
      } catch (e) {
        setOptimistic((prev) => prev.filter((o) => o.id !== id));
        // Give the words back, unless something new was typed meanwhile.
        setText((current) => (current === "" ? content : current));
        setFailure(toRpcError(e).message);
      }
    });
  }, [text, connected, canSend, session, machine.id, chatSessionId, takeReport, resolveNow]);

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
    body: c.kind === "question" ? (questionsOf(c.input)[0]?.question ?? null) : c.kind === "permission" ? requestOf(c.toolName, c.input) : null,
    toolName: c.kind === "permission" ? c.toolName : null,
    isCommand: c.kind === "permission" && c.toolName === "Bash",
    stepCount: c.kind === "plan" ? (planOf(c.input).match(/^\s{0,3}\d+[.)]\s/gm)?.length ?? null) : null,
    waitingSince: null,
    lasting: c.kind === "permission" ? lastingOptions(acpOptionsOf(c.input)) : null,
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
        // A relayed session that ended is opened again from the banner.
        actions={
          status?.state === "ended" ? undefined : (
            <PillRow>
              <PillButton label={t("offline_retry")} onPress={() => void client.command("resume_connections").catch(() => undefined)} />
            </PillRow>
          )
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
                // An approved plan leaves plan mode (the host reports it too): the next message must not
                // put the agent back in it.
                tap({ plan: false });
                rememberSession(machine.id, chatSessionId, { plan: false });
              })
            }
            onDeny={() =>
              void respond(c, () =>
                session.rpc.call("submit_agent_approval", { ...ids, tool_use_id: c.toolUseId, approved: false }),
              )
            }
            onAllow={(optionId) =>
              void respond(c, () =>
                session.rpc.call("submit_agent_approval", {
                  ...ids,
                  tool_use_id: c.toolUseId,
                  approved: true,
                  ...optionIdParam(c.input, optionId),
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
              onPress={() => tap({ plan: !planMode })}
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
          onSubmit={async (answers, optionId) => {
            const params = { ...ids, tool_use_id: sheet.toolUseId, answers };
            const failed = await respond(sheet, () =>
              session.rpc.call("submit_agent_answer", optionId ? { ...params, option_id: optionId } : params),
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
            tap({ model: picked ? { backend_id: picked.backend_id, model: picked.model, label: picked.label } : null });
            setModelSheet(false);
          }}
        />
      </BottomSheet>
    </Screen>
  );
}
