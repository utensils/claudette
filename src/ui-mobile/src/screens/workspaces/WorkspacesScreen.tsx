import { useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { BottomSheet, Chip, GroupedList, ListRow, PillButton, PillRow, SectionHeader, SegmentedControl } from "../../design";
import {
  CHANGES_FEATURE,
  FEATURE,
  INBOX_FEATURE,
  errorMessage,
  useCan,
  useConnectionStatus,
  useFeatureGate,
  useInbox,
  useSession,
  type WorkspaceChurn,
} from "../../client";
import { asRecord } from "../../client/decode";
import { ConnectionBanner } from "../../shell/ConnectionBanner";
import { Notice } from "../../shell/Notice";
import { PhaseNotice } from "../../shell/PhaseNotice";
import { useNow } from "../../shell/time";
import { screenPhase, useHostData } from "../../shell/useHostData";
import type { ActiveConnection, InitialData } from "../../types";
import { baseBranch, buildRows, groupByRepository, pickSession, segmentOf, type Segment, type WorkspaceRowData } from "./model";
import { WorkspaceRow, type RowAction } from "./WorkspaceRow";
import styles from "./Workspaces.module.css";

export interface ChatTarget {
  chatSessionId: string;
  workspaceId: string;
  title: string | null;
}

export interface ChangesTarget {
  workspaceId: string;
  name: string;
  branch: string;
  worktreePath: string | null;
  /** The repository's base branch, if the host says. */
  base: string | null;
  archived: boolean;
}

export interface WorkspacesScreenProps {
  machine: ActiveConnection;
  onPairAgain: () => void;
  onOpenChat: (chat: ChatTarget) => void;
  onOpenChanges: (target: ChangesTarget) => void;
  onNewTask: () => void;
}

interface Loaded {
  initial: InitialData;
  churn: Map<string, WorkspaceChurn>;
}

type Confirm = { action: "stop" | "archive"; row: WorkspaceRowData };

const SEGMENTS: Segment[] = ["active", "recent", "archived"];

/**
 * The Workspaces tab: workspaces grouped by repository under Active, Recent
 * and Archived, one line of state each. Opening a row opens its chat; Stop,
 * Archive and Restore are on a swipe and, for VoiceOver and keyboards, in the
 * row's More sheet. Stop and Archive ask first.
 */
export function WorkspacesScreen({ machine, onPairAgain, onOpenChat, onOpenChanges, onNewTask }: WorkspacesScreenProps) {
  const { t } = useTranslation("workspaces");
  const { t: tShell } = useTranslation("shell");
  const id = machine.id;
  const session = useSession(id);
  const gate = useFeatureGate(id, FEATURE.chat);
  const inboxGate = useFeatureGate(id, INBOX_FEATURE);
  const status = useConnectionStatus(id);
  const connected = status?.state === "connected";
  const inbox = useInbox(id);
  const canStop = useCan(id, FEATURE.chat, "stop_agent");
  const canArchive = useCan(id, FEATURE.chat, "archive_workspace");
  const canRestore = useCan(id, FEATURE.restoreWorkspace, "restore_workspace");
  const canCreate = useCan(id, FEATURE.chat, "create_workspace");
  const canChat = useCan(id, FEATURE.chat, "create_chat_session");
  const hasChanges = useCan(id, FEATURE.diff);
  const now = useNow();

  const data = useHostData<Loaded>(
    id,
    async (s) => {
      const initial = await s.rpc.call("load_initial_data", {});
      const churn = new Map<string, WorkspaceChurn>();
      if (s.supports(CHANGES_FEATURE.churn)) {
        const ids = initial.workspaces.filter((w) => w.status !== "Archived").map((w) => w.id);
        if (ids.length > 0) {
          // Churn is garnish: a host that cannot count it still lists its workspaces.
          await s.rpc
            .call("get_workspace_churn", { workspace_ids: ids })
            .then((rows) => rows.forEach((r) => churn.set(r.workspace_id, r)))
            .catch(() => undefined);
        }
      }
      return { initial, churn };
    },
    { enabled: gate === "supported", cache: "workspaces" },
  );

  const [chosen, setChosen] = useState<Segment | null>(null);
  const [swiped, setSwiped] = useState<string | null>(null);
  const [more, setMore] = useState<WorkspaceRowData | null>(null);
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [kept, setKept] = useState<{ name: string; path: string } | null>(null);
  const [working, setWorking] = useState<ReadonlySet<string>>(new Set());
  const inFlight = useRef(new Set<string>());

  const rows = useMemo(
    () => (data.data ? buildRows(data.data.initial.workspaces, inbox.needsYou, inbox.running, data.data.churn) : []),
    [data.data, inbox.needsYou, inbox.running],
  );
  const repositories = data.data?.initial.repositories ?? [];
  const counts: Record<Segment, number> = {
    active: rows.filter((r) => segmentOf(r) === "active").length,
    recent: rows.filter((r) => segmentOf(r) === "recent").length,
    archived: rows.filter((r) => segmentOf(r) === "archived").length,
  };
  const segment: Segment = chosen ?? (counts.active > 0 ? "active" : counts.recent > 0 ? "recent" : counts.archived > 0 ? "archived" : "active");
  const groups = groupByRepository(rows, segment, repositories);

  const actionsFor = (row: WorkspaceRowData): RowAction[] => {
    if (row.kind === "archived") return canRestore ? ["restore"] : [];
    const list: RowAction[] = [];
    if (row.runningSessionIds.length > 0 && canStop) list.push("stop");
    if (canArchive) list.push("archive");
    return list;
  };

  const perform = async (action: RowAction, row: WorkspaceRowData) => {
    if (action === "stop") {
      for (const chatSessionId of row.runningSessionIds) await session.rpc.call("stop_agent", { chat_session_id: chatSessionId });
      await session.inbox.refresh();
    } else if (action === "archive") {
      // An older host answers null.
      const path = asRecord(await session.rpc.call("archive_workspace", { workspace_id: row.id }))?.kept_worktree_path;
      if (typeof path === "string") setKept({ name: row.name, path });
    } else {
      await session.rpc.call("restore_workspace", { workspace_id: row.id });
    }
    await data.refresh();
  };

  // One action per workspace at a time, so a double tap sends once.
  const run = async (action: RowAction, row: WorkspaceRowData) => {
    if (inFlight.current.has(row.id)) return;
    inFlight.current.add(row.id);
    setWorking(new Set(inFlight.current));
    setFailure(null);
    setKept(null);
    try {
      await perform(action, row);
    } catch (e) {
      setFailure(errorMessage(e));
    } finally {
      inFlight.current.delete(row.id);
      setWorking(new Set(inFlight.current));
    }
  };

  const request = (action: RowAction, row: WorkspaceRowData) => {
    setMore(null);
    if (action === "restore") void run(action, row);
    else setConfirm({ action, row });
  };

  const open = async (row: WorkspaceRowData) => {
    const key = `open:${row.id}`;
    if (inFlight.current.has(key)) return;
    inFlight.current.add(key);
    setFailure(null);
    try {
      let chatSessionId = row.chatSessionId;
      if (!chatSessionId) {
        const sessions = await session.rpc.call("list_chat_sessions", { workspace_id: row.id });
        chatSessionId = pickSession(sessions)?.id ?? null;
      }
      if (!chatSessionId) {
        if (!canChat) throw new Error(t("no_chat_view_only"));
        chatSessionId = (await session.rpc.call("create_chat_session", { workspace_id: row.id })).id;
      }
      onOpenChat({ chatSessionId, workspaceId: row.id, title: row.name });
    } catch (e) {
      setFailure(errorMessage(e));
    } finally {
      inFlight.current.delete(key);
    }
  };

  const phase = screenPhase({ gate, linkState: status?.state, hasData: data.data !== null, error: data.error });
  let content;
  if (phase === "content") {
    content = (
      <>
        {data.error ? (
          <div role="alert" className={styles.alert}>
            <Chip variant="bad" icon="warning">
              {t("refresh_failed")}
            </Chip>
            <span>{data.error}</span>
          </div>
        ) : null}
        {failure ? (
          <div role="alert" className={styles.alert}>
            <Chip variant="bad" icon="warning">
              {t("action_failed")}
            </Chip>
            <span>{failure}</span>
          </div>
        ) : null}
        {kept ? (
          <div role="status" className={styles.alert}>
            <Chip variant="warn" icon="warning">
              {t("files_kept")}
            </Chip>
            <span>{t("files_kept_body", kept)}</span>
          </div>
        ) : null}
        {canCreate && repositories.length > 0 ? (
          <PillRow>
            <PillButton label={t("new_task")} variant="primary" icon="add" onPress={onNewTask} disabled={!connected} />
          </PillRow>
        ) : null}
        <SegmentedControl
          label={t("filter")}
          value={segment}
          onChange={setChosen}
          options={SEGMENTS.map((s) => ({ value: s, label: `${t(`segment_${s}`)}${counts[s] > 0 ? ` ${counts[s]}` : ""}` }))}
        />
        {inboxGate === "unsupported" ? <p className={styles.note}>{t("no_live_state")}</p> : null}
        {groups.length === 0 ? (
          <Notice glyph="done" title={t(`empty_${segment}_title`)} body={t(`empty_${segment}_body`)} />
        ) : (
          groups.map((g) => (
            <section key={g.id} className={styles.section} aria-label={g.name ?? t("unknown_repository")}>
              <SectionHeader title={g.name ?? t("unknown_repository")} trailing={g.rows.length} />
              <ul className={styles.list} aria-label={t("list_label", { repository: g.name ?? t("unknown_repository") })}>
                {g.rows.map((row) => (
                  <WorkspaceRow
                    key={row.id}
                    row={row}
                    now={now}
                    actions={actionsFor(row)}
                    busy={working.has(row.id) || !connected}
                    swiped={swiped === row.id}
                    onSwiped={(o) => setSwiped(o ? row.id : null)}
                    onOpen={() => void open(row)}
                    onMore={() => setMore(row)}
                    onAction={(a) => request(a, row)}
                  />
                ))}
              </ul>
            </section>
          ))
        )}
      </>
    );
  } else if (phase === "auth") {
    content = null; // the banner says why
  } else {
    content = (
      <PhaseNotice
        phase={phase}
        machine={machine.name}
        feature={tShell("tab_workspaces")}
        error={data.error}
        onRetry={() => void data.refresh()}
        loadingTitle={t("loading_title")}
      />
    );
  }

  const moreRow = more;
  const moreActions = moreRow ? actionsFor(moreRow) : [];
  return (
    <>
      <ConnectionBanner connectionId={id} name={machine.name} onPairAgain={onPairAgain} updatedAt={data.fetchedAt} />
      {content}
      <BottomSheet open={moreRow !== null} onClose={() => setMore(null)} label={t("sheet_label", { name: moreRow?.name ?? "" })}>
        {moreRow ? <h2 className={styles.sheetTitle}>{moreRow.name}</h2> : null}
        {moreRow ? (
          <GroupedList label={t("sheet_list", { name: moreRow.name })}>
            <ListRow
              title={t("open_chat")}
              onPress={() => {
                setMore(null);
                void open(moreRow);
              }}
            />
            {hasChanges && moreRow.kind !== "archived" ? (
              <ListRow
                title={t("open_changes")}
                onPress={() => {
                  setMore(null);
                  onOpenChanges({
                    workspaceId: moreRow.id,
                    name: moreRow.name,
                    branch: moreRow.branch,
                    worktreePath: moreRow.worktreePath,
                    base: baseBranch(repositories, data.data?.initial.default_branches, moreRow.repositoryId),
                    archived: false,
                  });
                }}
              />
            ) : null}
            {moreActions.map((a) => (
              <ListRow key={a} title={t(`action_${a}`)} subtitle={t(`action_${a}_hint`)} onPress={() => request(a, moreRow)} />
            ))}
          </GroupedList>
        ) : null}
      </BottomSheet>
      <BottomSheet open={confirm !== null} onClose={() => setConfirm(null)} label={confirm ? t(`confirm_${confirm.action}_title`, { name: confirm.row.name }) : ""}>
        {confirm ? (
          <>
            <h2 className={styles.sheetTitle}>{t(`confirm_${confirm.action}_title`, { name: confirm.row.name })}</h2>
            <p className={styles.confirmText}>{t(`confirm_${confirm.action}_body`, { name: confirm.row.name })}</p>
            <PillRow>
              <PillButton label={t("cancel")} variant="ghost" onPress={() => setConfirm(null)} />
              <PillButton
                label={t(`confirm_${confirm.action}_button`)}
                disabled={working.has(confirm.row.id)}
                onPress={() => {
                  const { action, row } = confirm;
                  setConfirm(null);
                  void run(action, row);
                }}
              />
            </PillRow>
          </>
        ) : null}
      </BottomSheet>
    </>
  );
}
