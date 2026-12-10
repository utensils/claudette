import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { cx } from "../../design/cx";
import { Card, Chip, Composer, Icon, NavBar, PillButton, PillRow, SegmentedControl, SectionHeader, type ChipVariant } from "../../design";
import {
  CHANGES_FEATURE,
  FEATURE,
  USAGE_FEATURE,
  errorMessage,
  useCan,
  useConnectionStatus,
  useFeatureGate,
  useSession,
  type CiCheck,
  type DiffFilesResult,
  type FileDiff,
  type PrStatus,
  type PullRequest,
  type WorkspaceCommits,
} from "../../client";
import { ConnectionBanner } from "../../shell/ConnectionBanner";
import { Notice } from "../../shell/Notice";
import { PhaseNotice } from "../../shell/PhaseNotice";
import { Screen } from "../../shell/Screen";
import { longAgo, useNow } from "../../shell/time";
import { screenPhase, useHostData } from "../../shell/useHostData";
import type { ActiveConnection } from "../../types";
import { pickSession } from "../workspaces/model";
import type { ChangesTarget } from "../workspaces/WorkspacesScreen";
import { recallSession } from "../../chat/sessionSettings";
import { listedIn, rereadReport, resolveTurnSettings, sendParams, SETTINGS_REREAD_MS, withinMs } from "../../chat/turnSettings";
import { modelChoices } from "../../client/claudeModels";
import { CommentSheet } from "./CommentSheet";
import { hunkRange, quoteHunk, splitPath, statusKey } from "./format";
import { HunkView } from "./HunkView";
import { PullRequestSheet, type PullRequestDraft } from "./PullRequestSheet";
import { alreadyStored, failed, freshIdState, settled, takeId } from "../../shell/messageId";
import styles from "./Changes.module.css";

export interface ChangesScreenProps {
  machine: ActiveConnection;
  target: ChangesTarget;
  onBack: () => void;
  onPairAgain: () => void;
  onOpenChat: (chat: { chatSessionId: string; workspaceId: string; title: string | null }) => void;
}

type Tab = "files" | "commits" | "checks";

const CHECK_CHIP: Record<string, { variant: ChipVariant; key: "check_success" | "check_failure" | "check_pending" }> = {
  success: { variant: "ok", key: "check_success" },
  failure: { variant: "bad", key: "check_failure" },
  pending: { variant: "warn", key: "check_pending" },
};

/**
 * What a workspace changed: files with a unified hunk view, commits, and the
 * pull request's checks. Read-only apart from two actions: Comment sends a
 * chat message quoting the hunk on screen, and Open PR asks the desktop to
 * open (or return the existing) pull request and then shows it.
 */
export function ChangesScreen({ machine, target, onBack, onPairAgain, onOpenChat }: ChangesScreenProps) {
  const { t } = useTranslation("changes");
  const { t: tShell } = useTranslation("shell");
  const id = machine.id;
  const session = useSession(id);
  const status = useConnectionStatus(id);
  const connected = status?.state === "connected";
  const diffGate = useFeatureGate(id, FEATURE.diff);
  const commitsOn = useFeatureGate(id, CHANGES_FEATURE.commits) === "supported";
  const checksOn = useFeatureGate(id, CHANGES_FEATURE.prStatus) === "supported";
  const prGate = useFeatureGate(id, CHANGES_FEATURE.createPr);
  const canPr = useCan(id, CHANGES_FEATURE.createPr, "create_pull_request");
  const canComment = useCan(id, FEATURE.chat, "send_chat_message");
  const modelsGate = useFeatureGate(id, USAGE_FEATURE.modelList);
  const canChat = useCan(id, FEATURE.chat, "create_chat_session");
  const now = useNow();

  const files = useHostData<DiffFilesResult>(id, (s) => s.rpc.call("load_diff_files", { workspace_id: target.workspaceId }), { enabled: diffGate === "supported", cache: `files:${target.workspaceId}` });
  const commits = useHostData<WorkspaceCommits>(id, (s) => s.rpc.call("list_workspace_commits", { workspace_id: target.workspaceId }), { enabled: commitsOn, cache: `commits:${target.workspaceId}` });
  const checks = useHostData<PrStatus>(id, (s) => s.rpc.call("get_pr_status", { workspace_id: target.workspaceId }), { enabled: checksOn, cache: `checks:${target.workspaceId}` });

  const [tab, setTab] = useState<Tab>("files");
  const [filePath, setFilePath] = useState<string | null>(null);
  const [hunkIndex, setHunkIndex] = useState(0);
  const [commentOpen, setCommentOpen] = useState(false);
  const [prOpen, setPrOpen] = useState(false);
  const [created, setCreated] = useState<{ pr: PullRequest; isNew: boolean } | null>(null);
  const [sentTo, setSentTo] = useState<string | null>(null);
  const idState = useRef(freshIdState());
  const lastComment = useRef<string | null>(null);
  const opening = useRef(false);
  const [prBusy, setPrBusy] = useState(false);
  const [prFailure, setPrFailure] = useState<string | null>(null);
  const [prDraft, setPrDraft] = useState<PullRequestDraft | null>(null);

  const mergeBase = files.data?.merge_base ?? "";
  const diff = useHostData<{ path: string; diff: FileDiff }>(
    id,
    async (s) => {
      if (!filePath || !target.worktreePath) throw new Error(t("no_worktree"));
      return { path: filePath, diff: await s.rpc.call("load_file_diff", { worktree_path: target.worktreePath, file_path: filePath, merge_base: mergeBase }) };
    },
    { enabled: filePath !== null && mergeBase !== "", key: `${filePath}:${mergeBase}` },
  );
  const shown = diff.data && diff.data.path === filePath ? diff.data.diff : null;
  const hunk = shown && !shown.is_binary ? (shown.hunks[Math.min(hunkIndex, shown.hunks.length - 1)] ?? null) : null;

  const select = (path: string) => {
    setFilePath(path);
    setHunkIndex(0);
  };

  const pr = created?.pr ?? checks.data?.pull_request ?? null;
  const updatedAt = Math.max(files.fetchedAt ?? 0, commits.fetchedAt ?? 0, checks.fetchedAt ?? 0) || null;

  /** The newest live chat of the workspace, created if there is none and the role allows it. */
  const chatSessionId = async (): Promise<string> => {
    const sessions = await session.rpc.call("list_chat_sessions", { workspace_id: target.workspaceId });
    const existing = pickSession(sessions)?.id;
    if (existing) return existing;
    if (!canChat) throw new Error(t("no_chat"));
    return (await session.rpc.call("create_chat_session", { workspace_id: target.workspaceId })).id;
  };

  const sendComment = async (comment: string): Promise<string | null> => {
    if (!hunk || !filePath) return t("no_hunk");
    // Reused only after an attempt with no reply; a host error means the next try takes a new id (`shell/messageId.ts`).
    if (lastComment.current !== comment) settled(idState.current); // other words are a new message
    lastComment.current = comment;
    const { id: messageId, repeat } = takeId(idState.current);
    try {
      const chatId = await chatSessionId();
      // Keep the chat's plan mode and model: the host's report, else what this phone remembers
      // (`chat/turnSettings.ts`). Nothing is tapped here.
      const reported = await rereadReport(() => session.rpc.call("get_chat_snapshot", { chat_session_id: chatId, limit: 1 }));
      const remembered = recallSession(id, chatId);
      // A remembered model the host no longer lists is sent as the default, as in the chat.
      const listed =
        remembered.model && modelsGate === "supported"
          ? await withinMs(session.rpc.call("list_models", {}).then(modelChoices), SETTINGS_REREAD_MS)
          : undefined;
      const settings = resolveTurnSettings({ tapped: {}, reported: reported ?? null, remembered, isListed: listedIn(listed) });
      try {
        await session.rpc.call("send_chat_message", {
          chat_session_id: chatId,
          content: quoteHunk(filePath, hunk, comment),
          message_id: messageId,
          ...sendParams(settings),
        });
      } catch (e) {
        // A repeat of an attempt with no reply: the host already has the row, so the first attempt landed.
        if (!alreadyStored(e, repeat)) throw e;
      }
      settled(idState.current);
      setSentTo(chatId);
      setCommentOpen(false);
      return null;
    } catch (e) {
      failed(idState.current, e);
      return errorMessage(e);
    }
  };

  const startPrDraft = (): PullRequestDraft => ({ title: commits.data?.commits[0]?.subject ?? target.name, body: "", base: target.base ?? "main", draft: false });
  const currentPrDraft = prDraft ?? startPrDraft();

  const openPullRequest = async () => {
    // One request at a time, held in a ref as well as state so two taps in one frame send one.
    if (opening.current) return;
    opening.current = true;
    setPrBusy(true);
    setPrFailure(null);
    const draft = { ...currentPrDraft, title: currentPrDraft.title.trim(), base: currentPrDraft.base.trim() };
    try {
      const result = await session.rpc.call("create_pull_request", { workspace_id: target.workspaceId, ...draft });
      setCreated({ pr: result.pull_request, isNew: result.created });
      setPrDraft(null);
      setPrOpen(false);
      void checks.refresh();
    } catch (e) {
      setPrFailure(errorMessage(e));
    } finally {
      opening.current = false;
      setPrBusy(false);
    }
  };

  const phase = screenPhase({ gate: diffGate, linkState: status?.state, hasData: files.data !== null, error: files.error });
  const tabs: { value: Tab; label: string }[] = [
    { value: "files", label: t("tab_files") },
    ...(commitsOn ? [{ value: "commits" as const, label: commits.data ? t("tab_commits_count", { count: commits.data.commits.length }) : t("tab_commits") }] : []),
    ...(checksOn ? [{ value: "checks" as const, label: t("tab_checks") }] : []),
  ];
  const activeTab = tabs.some((x) => x.value === tab) ? tab : "files";
  const fileCount = files.data?.files.length;

  let body;
  if (phase === "content" && files.data) {
    body = (
      <>
        {pr ? <PullRequestCard pr={pr} isNew={created?.isNew ?? null} /> : null}
        {sentTo ? (
          <Card>
            <p className={styles.note}>{t("comment_sent")}</p>
            <PillRow>
              <PillButton label={t("open_chat")} variant="ghost" onPress={() => onOpenChat({ chatSessionId: sentTo, workspaceId: target.workspaceId, title: target.name })} />
            </PillRow>
          </Card>
        ) : null}
        {tabs.length > 1 ? <SegmentedControl label={t("tabs_label")} value={activeTab} onChange={setTab} options={tabs} /> : null}
        {activeTab === "files" ? (
          <FilesTab
            files={files.data}
            filePath={filePath}
            onSelect={select}
            diff={shown}
            diffLoading={filePath !== null && shown === null && diff.error === null}
            diffError={filePath !== null ? diff.error : null}
            hunkIndex={Math.min(hunkIndex, Math.max(0, (shown?.hunks.length ?? 1) - 1))}
            onHunk={setHunkIndex}
          />
        ) : null}
        {activeTab === "commits" && commitsOn ? <CommitsTab data={commits} now={now} /> : null}
        {activeTab === "checks" && checksOn ? <ChecksTab data={checks} pr={pr} /> : null}
        {files.error ? (
          <div role="alert" className={styles.alert}>
            <Chip variant="bad" icon="warning">
              {t("refresh_failed")}
            </Chip>
            <span>{files.error}</span>
          </div>
        ) : null}
      </>
    );
  } else if (phase === "auth") {
    body = null;
  } else {
    body = (
      <PhaseNotice
        phase={phase === "content" ? "loading" : phase}
        machine={machine.name}
        feature={t("title")}
        error={files.error}
        onRetry={() => void files.refresh()}
        loadingTitle={t("loading_title")}
      />
    );
  }

  const prDisabled = !connected || target.archived || (target.worktreePath === null);
  const footer =
    phase === "content" ? (
      <Composer>
        {!canComment ? <p className={styles.note}>{tShell("view_only", { action: t("action_comment") })}</p> : null}
        {prGate === "supported" && !canPr ? <p className={styles.note}>{tShell("view_only", { action: t("action_open_pr") })}</p> : null}
        <PillRow>
          {canComment ? (
            <PillButton
              label={t("comment")}
              variant="ghost"
              icon="chat"
              disabled={!connected || hunk === null || activeTab !== "files"}
              onPress={() => setCommentOpen(true)}
            />
          ) : null}
          {prGate === "supported" && canPr ? (
            <PillButton label={t("open_pr")} variant="primary" icon="pull-request" disabled={prDisabled || prBusy} onPress={() => setPrOpen(true)} />
          ) : null}
        </PillRow>
      </Composer>
    ) : undefined;

  const subtitle = [target.branch, fileCount !== undefined ? t("files_count", { count: fileCount }) : null].filter(Boolean).join(" · ");
  return (
    <Screen header={<NavBar variant="compact" title={t("title")} subtitle={subtitle} onBack={onBack} />} footer={footer}>
      <ConnectionBanner connectionId={id} name={machine.name} onPairAgain={onPairAgain} updatedAt={updatedAt} />
      {body}
      {commentOpen && hunk && filePath ? (
        <CommentSheet
          open
          about={t("comment_about", { path: filePath, from: hunkRange(hunk)[0], to: hunkRange(hunk)[1] })}
          onClose={() => {
            settled(idState.current);
            setCommentOpen(false);
          }}
          onSend={sendComment}
        />
      ) : null}
      {prOpen ? (
        <PullRequestSheet
          open
          draft={currentPrDraft}
          onDraft={setPrDraft}
          busy={prBusy}
          failure={prFailure}
          onClose={() => setPrOpen(false)}
          onSubmit={() => void openPullRequest()}
        />
      ) : null}
    </Screen>
  );
}

interface FilesTabProps {
  files: DiffFilesResult;
  filePath: string | null;
  onSelect: (path: string) => void;
  diff: FileDiff | null;
  diffLoading: boolean;
  diffError: string | null;
  hunkIndex: number;
  onHunk: (index: number) => void;
}

function FilesTab({ files, filePath, onSelect, diff, diffLoading, diffError, hunkIndex, onHunk }: FilesTabProps) {
  const { t } = useTranslation("changes");
  if (files.files.length === 0) return <Notice glyph="done" title={t("empty_files_title")} body={t("empty_files_body")} />;
  const hunks = diff && !diff.is_binary ? diff.hunks : [];
  // The host counts no lines for a file git does not track yet (it lists +0 -0), so it gets a marker, not zeros.
  const untracked = new Set((files.staged_files?.untracked ?? []).map((u) => u.path));
  return (
    <>
      <ul className={styles.list} aria-label={t("files_list")}>
        {files.files.map((f) => {
          const { name, dir } = splitPath(f.path);
          const on = f.path === filePath;
          return (
            <li key={f.path} className={styles.item}>
              <button type="button" className={cx(styles.file, on && styles.selected)} aria-pressed={on} aria-label={`${f.path}, ${t(`status_${statusKey(f.status)}`)}${untracked.has(f.path) ? `, ${t("untracked_label")}` : ""}`} onClick={() => onSelect(f.path)}>
                <Icon name="file-code" size={18} />
                <span className={styles.text}>
                  <span className={styles.name}>{name}</span>
                  {dir ? <span className={styles.sub}>{dir}</span> : null}
                </span>
                {untracked.has(f.path) ? (
                  <Chip variant="neutral">{t("untracked")}</Chip>
                ) : (
                  <span className={styles.counts}>
                    <span className={styles.added}>+{f.additions ?? 0}</span>
                    <span className={styles.removed}>−{f.deletions ?? 0}</span>
                  </span>
                )}
              </button>
            </li>
          );
        })}
      </ul>
      {filePath ? (
        <Card as="section">
          <h2 className={styles.hunkTitle}>{filePath}</h2>
          {diffLoading ? <p className={styles.note}>{t("diff_loading")}</p> : null}
          {diffError ? (
            <div role="alert" className={styles.alert}>
              <Chip variant="bad" icon="warning">
                {t("diff_failed")}
              </Chip>
              <span>{diffError}</span>
            </div>
          ) : null}
          {diff?.is_binary ? <p className={styles.note}>{t("binary")}</p> : null}
          {diff && !diff.is_binary && hunks.length === 0 ? <p className={styles.note}>{t("no_hunks")}</p> : null}
          {hunks.length > 0 ? (
            <>
              <div className={styles.hunkBar}>
                <span className={styles.note}>{t("hunk_position", { current: hunkIndex + 1, total: hunks.length })}</span>
                {hunks.length > 1 ? (
                  <PillRow>
                    <PillButton label={t("hunk_previous")} variant="ghost" disabled={hunkIndex === 0} onPress={() => onHunk(hunkIndex - 1)} />
                    <PillButton label={t("hunk_next")} variant="ghost" disabled={hunkIndex >= hunks.length - 1} onPress={() => onHunk(hunkIndex + 1)} />
                  </PillRow>
                ) : null}
              </div>
              <HunkView hunk={hunks[hunkIndex]} />
            </>
          ) : null}
        </Card>
      ) : (
        <p className={styles.note}>{t("pick_file")}</p>
      )}
    </>
  );
}

function CommitsTab({ data, now }: { data: ReturnType<typeof useHostData<WorkspaceCommits>>; now: number }) {
  const { t } = useTranslation("changes");
  const { t: tShell } = useTranslation("shell");
  if (!data.data) {
    return data.error ? (
      <Notice glyph="stopped" title={t("commits_failed")} body={data.error} actions={<PillRow><PillButton label={tShell("retry")} onPress={() => void data.refresh()} /></PillRow>} />
    ) : (
      <Notice glyph="running" title={tShell("loading_title")} />
    );
  }
  if (data.data.commits.length === 0) return <Notice glyph="done" title={t("empty_commits_title")} body={t("empty_commits_body")} />;
  return (
    <>
      <ul className={styles.list} aria-label={t("commits_list")}>
        {data.data.commits.map((c) => (
          <li key={c.hash} className={styles.item}>
            <div className={styles.file}>
              <span className={styles.text}>
                <span className={styles.name}>{c.subject}</span>
                <span className={styles.sub}>
                  {c.short_hash} · {c.author} · {longAgo(tShell, Date.parse(c.date), now)}
                </span>
              </span>
              <span className={styles.counts}>
                <span className={styles.added}>+{c.additions}</span>
                <span className={styles.removed}>−{c.deletions}</span>
              </span>
            </div>
          </li>
        ))}
      </ul>
      {data.data.truncated ? <p className={styles.note}>{t("commits_truncated", { count: data.data.commits.length })}</p> : null}
    </>
  );
}

function ChecksTab({ data, pr }: { data: ReturnType<typeof useHostData<PrStatus>>; pr: PullRequest | null }) {
  const { t } = useTranslation("changes");
  const { t: tShell } = useTranslation("shell");
  const status = data.data;
  if (!status) {
    return data.error ? (
      <Notice glyph="stopped" title={t("checks_failed")} body={data.error} actions={<PillRow><PillButton label={tShell("retry")} onPress={() => void data.refresh()} /></PillRow>} />
    ) : (
      <Notice glyph="running" title={tShell("loading_title")} />
    );
  }
  return (
    <>
      {status.error ? (
        <div role="alert" className={styles.alert}>
          <Chip variant="warn" icon="warning">
            {t("checks_provider_error")}
          </Chip>
          <span>{status.error}</span>
        </div>
      ) : null}
      {status.checks.length === 0 ? (
        <Notice
          glyph="idle"
          title={status.provider === null ? t("no_provider_title") : t("no_checks_title")}
          body={status.provider === null ? t("no_provider_body") : pr ? t("no_checks_body") : t("no_pr_body")}
        />
      ) : (
        <>
          <SectionHeader title={t("checks_overall")} trailing={<CheckChip status={status.ci_status} />} />
          <ul className={styles.list} aria-label={t("checks_list")}>
            {status.checks.map((c: CiCheck) => (
              <li key={c.name} className={styles.item}>
                <div className={styles.file}>
                  <span className={styles.text}>
                    <span className={styles.name}>{c.name}</span>
                  </span>
                  <CheckChip status={c.status} />
                </div>
              </li>
            ))}
          </ul>
        </>
      )}
    </>
  );
}

function CheckChip({ status }: { status: string | null }) {
  const { t } = useTranslation("changes");
  if (status === null) return <Chip>{t("check_none")}</Chip>;
  const known = CHECK_CHIP[status];
  return <Chip variant={known?.variant ?? "neutral"}>{known ? t(known.key) : status}</Chip>;
}

const PR_STATE_KEY = { open: "pr_state_open", draft: "pr_state_draft", merged: "pr_state_merged", closed: "pr_state_closed" } as const;

function PullRequestCard({ pr, isNew }: { pr: PullRequest; isNew: boolean | null }) {
  const { t } = useTranslation("changes");
  const stateKey = PR_STATE_KEY[pr.state as keyof typeof PR_STATE_KEY];
  const prStateLabel = (state: string) => (stateKey ? t(stateKey) : state);
  return (
    <Card as="section">
      <Chip variant={pr.state === "merged" ? "ok" : pr.state === "closed" ? "bad" : "neutral"} icon="pull-request">
        {t("pr_state", { number: pr.number, state: prStateLabel(pr.state) })}
      </Chip>
      <h2 className={styles.prTitle}>{pr.title}</h2>
      <p className={styles.prLink}>{t("pr_branches", { branch: pr.branch, base: pr.base })}</p>
      {isNew === false ? <p className={styles.note}>{t("pr_existing")}</p> : null}
      <p className={styles.prLink}>{pr.url}</p>
    </Card>
  );
}
