import { useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { BottomSheet, Card, Chip, Composer, GroupedList, Icon, IconButton, ListRow, NavBar, PillButton, PillRow, Switch } from "../../design";
import { ChoiceList } from "../../components/ChoiceList";
import { TextArea } from "../../components/TextArea";
import {
  FEATURE,
  errorMessage,
  PHOTO_LIMITS,
  USAGE_FEATURE,
  useCan,
  useConnectionStatus,
  useFeatureGate,
  useSession,
} from "../../client";
import { modelChoices } from "../../client/claudeModels";
import { rememberSession } from "../../chat/sessionSettings";
import { resolveTurnSettings, sendParams } from "../../chat/turnSettings";
import { decodeModelList } from "../wire";
import { ConnectionBanner } from "../../shell/ConnectionBanner";
import { Notice } from "../../shell/Notice";
import { PhaseNotice } from "../../shell/PhaseNotice";
import { Screen } from "../../shell/Screen";
import { screenPhase, useHostData } from "../../shell/useHostData";
import type { ActiveConnection } from "../../types";
import { alreadyStored, failed, freshIdState, settled, takeId } from "../../shell/messageId";
import { admit, readBase64, isSmall, kilobytes, megabytes, slugFrom, titleFrom, type Photo, type PhotoProblem } from "./photos";
import styles from "./NewTask.module.css";

export interface NewTaskScreenProps {
  machine: ActiveConnection;
  onCancel: () => void;
  onPairAgain: () => void;
  /** The task started: open its chat. */
  onStarted: (chat: { chatSessionId: string; workspaceId: string; title: string | null }) => void;
}

interface Created {
  workspaceId: string;
  chatSessionId: string | null;
  name: string;
}

interface ModelChoice {
  id: string;
  label: string;
  backendId: string | null;
  model: string | null;
}

const DEFAULT_CHOICE = "";


/**
 * Start a task from the phone: pick the repository, the model and whether the
 * agent plans first, describe it, attach photos, and Start. Start creates the
 * workspace and sends the first message. A send that fails after the workspace
 * exists does not create another one: the screen keeps the workspace, says so,
 * and retries only the send (with the same message id) or opens the workspace.
 */
export function NewTaskScreen({ machine, onCancel, onPairAgain, onStarted }: NewTaskScreenProps) {
  const { t } = useTranslation("newtask");
  const mb = (bytes: number) => (isSmall(bytes) ? t("size_kb", { value: kilobytes(bytes) }) : t("size_mb", { value: megabytes(bytes) }));
  const { t: tShell } = useTranslation("shell");
  const id = machine.id;
  const session = useSession(id);
  const gate = useFeatureGate(id, FEATURE.chat);
  const status = useConnectionStatus(id);
  const connected = status?.state === "connected";
  const canCreate = useCan(id, FEATURE.chat, "create_workspace");
  const canSend = useCan(id, FEATURE.chat, "send_chat_message");
  const modelsOn = useFeatureGate(id, USAGE_FEATURE.modelList) === "supported";
  const photosGate = useFeatureGate(id, USAGE_FEATURE.photoAttachments) === "supported";
  const canPhotos = useCan(id, USAGE_FEATURE.photoAttachments, "send_chat_photos");

  const repos = useHostData(id, (s) => s.rpc.call("load_initial_data", {}), { enabled: gate === "supported" && canCreate, cache: "initial" });
  const models = useHostData(
    id,
    async (s) => {
      const list = decodeModelList(await s.rpc.call("list_models", {}));
      if (!list) throw new Error(t("models_unreadable"));
      return list;
    },
    { enabled: gate === "supported" && modelsOn, cache: "models" },
  );

  const [repoId, setRepoId] = useState<string | null>(null);
  const [modelId, setModelId] = useState(DEFAULT_CHOICE);
  const [planFirst, setPlanFirst] = useState(false);
  const [description, setDescription] = useState("");
  const [photos, setPhotos] = useState<Photo[]>([]);
  const [problems, setProblems] = useState<PhotoProblem[]>([]);
  const [sheet, setSheet] = useState<"repo" | "model" | null>(null);
  const [starting, setStarting] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [created, setCreated] = useState<Created | null>(null);
  const idState = useRef(freshIdState());
  const busy = useRef(false);
  const finished = useRef(false);
  const fileInput = useRef<HTMLInputElement>(null);

  const repositories = useMemo(() => repos.data?.repositories ?? [], [repos.data]);
  const repo = repositories.find((r) => r.id === (repoId ?? repositories[0]?.id));

  const choices = useMemo<ModelChoice[]>(() => {
    const list: ModelChoice[] = [{ id: DEFAULT_CHOICE, label: t("model_default"), backendId: null, model: null }];
    if (models.data) for (const m of modelChoices(models.data)) list.push({ id: m.id, label: m.label, backendId: m.backend_id, model: m.model });
    return list;
  }, [models.data, t]);
  const choice = choices.find((c) => c.id === modelId) ?? choices[0];

  const addFiles = async (files: FileList | null) => {
    if (!files || files.length === 0) return;
    const { accepted, problems: refused } = admit(photos, Array.from(files));
    setProblems(refused);
    try {
      const read = await Promise.all(accepted.map(async (f, i) => ({ id: `${Date.now()}-${i}-${f.name}`, name: f.name, size: f.size, data: await readBase64(f) })));
      settled(idState.current);
      setPhotos((prev) => [...prev, ...read]);
    } catch {
      setProblems((prev) => [...prev, { kind: "type", name: "" }]);
    }
    if (fileInput.current) fileInput.current.value = "";
  };

  const problemText = (p: PhotoProblem): string => {
    switch (p.kind) {
      case "type":
        return t("photo_type", { name: p.name });
      case "too_large":
        return t("photo_too_large", { name: p.name, limit: mb(PHOTO_LIMITS.maxBytesPerPhoto) });
      case "too_many":
        return t("photo_too_many", { count: PHOTO_LIMITS.maxPhotos });
      case "total":
        return t("photo_total", { limit: mb(PHOTO_LIMITS.maxTotalBytes) });
    }
  };

  const sendFirstMessage = async (target: Created): Promise<void> => {
    let chatId = target.chatSessionId;
    if (!chatId) {
      chatId = (await session.rpc.call("create_chat_session", { workspace_id: target.workspaceId })).id;
      setCreated({ ...target, chatSessionId: chatId });
    }
    // The id is reused only after an attempt with no reply (see `shell/messageId.ts`); after a host error it is new.
    const { id: messageId, repeat } = takeId(idState.current);
    // A new chat: its settings are the ones chosen here, as taps through the shared resolver.
    const chosen = resolveTurnSettings({
      tapped: {
        plan: planFirst,
        model: choice.backendId && choice.model ? { backend_id: choice.backendId, model: choice.model, label: choice.label } : null,
      },
      reported: null,
      remembered: {},
    });
    const common = {
      chat_session_id: chatId,
      content: description.trim(),
      message_id: messageId,
      ...sendParams(chosen),
    };
    try {
      if (photos.length > 0) {
        await session.rpc.call("send_chat_photos", { ...common, photos: photos.map((p) => ({ data_base64: p.data })) });
      } else {
        await session.rpc.call("send_chat_message", common);
      }
    } catch (e) {
      // A repeat of an attempt with no reply: the host already has the row, so the first attempt landed.
      // Photos have their own answer (`duplicate: true`), so only a plain message is read this way.
      if (photos.length > 0 || !alreadyStored(e, repeat)) throw e;
    }
    settled(idState.current);
    finished.current = true;
    // An older host does not report a session's plan mode or model: the chat shows what this started it with.
    rememberSession(id, chatId, chosen);
    onStarted({ chatSessionId: chatId, workspaceId: target.workspaceId, title: target.name });
  };

  const start = async () => {
    if (busy.current || finished.current || !repo || description.trim() === "") return;
    busy.current = true;
    setStarting(true);
    setFailure(null);
    try {
      let target = created;
      if (!target) {
        const name = slugFrom(titleFrom(description));
        const made = await session.rpc.call("create_workspace", { repo_id: repo.id, name });
        target = { workspaceId: made.workspace.id, chatSessionId: made.default_session_id, name: titleFrom(description) || made.workspace.name };
        setCreated(target);
      }
      await sendFirstMessage(target);
    } catch (e) {
      failed(idState.current, e);
      setFailure(errorMessage(e));
    } finally {
      busy.current = false;
      setStarting(false);
    }
  };

  const phase = screenPhase({ gate, linkState: status?.state, hasData: repos.data !== null, error: repos.error });
  let body;
  if (gate === "supported" && !canCreate) {
    body = <Notice glyph="sleeping" title={t("operator_title")} body={t("operator_body")} />;
  } else if (phase === "content" && repos.data) {
    body =
      repositories.length === 0 ? (
        <Notice glyph="idle" title={t("no_repos_title")} body={t("no_repos_body", { name: machine.name })} />
      ) : (
        <div className={styles.form}>
          <GroupedList label={t("settings")}>
            <ListRow
              title={t("repository")}
              subtitle={repo ? [repo.name, repo.base_branch].filter(Boolean).join(" · ") : undefined}
              trailing={created ? undefined : <Icon name="chevron-right" size={16} />}
              onPress={created ? undefined : () => setSheet("repo")}
              className=""
            />
            {modelsOn ? (
              <ListRow title={t("model")} subtitle={choice.label} trailing={<Icon name="chevron-right" size={16} />} onPress={() => setSheet("model")} />
            ) : null}
            <ListRow title={t("plan_first")} subtitle={t("plan_first_hint")} trailing={<Switch label={t("plan_first")} checked={planFirst} onChange={setPlanFirst} />} />
          </GroupedList>
          {models.error && modelsOn ? <p className={styles.note}>{t("models_failed", { reason: models.error })}</p> : null}
          <p className={styles.label}>{t("description")}</p>
          <TextArea label={t("description")} value={description} onChange={(v) => {
              settled(idState.current);
              setDescription(v);
            }} placeholder={t("description_placeholder")} rows={6} disabled={starting} />
          {photosGate && canPhotos ? (
            <>
              {photos.length > 0 ? (
                <ul className={styles.photos} aria-label={t("photos")}>
                  {photos.map((p) => (
                    <li key={p.id} className={styles.photo}>
                      <span className={styles.photoName}>{p.name}</span>
                      <span className={styles.photoSize}>{mb(p.size)}</span>
                      <IconButton icon="close" variant="plain" label={t("photo_remove", { name: p.name })} onPress={() => {
                          settled(idState.current);
                          setPhotos((prev) => prev.filter((x) => x.id !== p.id));
                        }} />
                    </li>
                  ))}
                </ul>
              ) : null}
              <PillRow>
                <PillButton
                  label={t("add_photos")}
                  variant="ghost"
                  icon="attach"
                  disabled={starting || photos.length >= PHOTO_LIMITS.maxPhotos}
                  onPress={() => fileInput.current?.click()}
                />
              </PillRow>
              <input
                ref={fileInput}
                type="file"
                accept="image/png,image/jpeg,image/gif,image/webp"
                multiple
                className={styles.hidden}
                aria-label={t("add_photos")}
                onChange={(e) => void addFiles(e.target.files)}
              />
              <p className={styles.note}>{t("photo_metadata")}</p>
              <p className={styles.note}>{t("photo_limits", { count: PHOTO_LIMITS.maxPhotos, each: mb(PHOTO_LIMITS.maxBytesPerPhoto), total: mb(PHOTO_LIMITS.maxTotalBytes) })}</p>
              {problems.map((p, i) => (
                <div key={i} role="alert" className={styles.alert}>
                  <Chip variant="warn" icon="warning">
                    {t("photo_skipped")}
                  </Chip>
                  <span>{problemText(p)}</span>
                </div>
              ))}
            </>
          ) : null}
          {!canSend ? <p className={styles.note}>{tShell("view_only", { action: t("action_send") })}</p> : null}
          {created ? (
            <Card as="section">
              <div className={styles.recovery}>
                <h2 className={styles.recoveryTitle}>{t("recovery_title", { name: created.name })}</h2>
                <p className={styles.note}>{t("recovery_body")}</p>
                <PillRow>
                  <PillButton
                    label={t("recovery_open")}
                    variant="ghost"
                    onPress={() => created.chatSessionId && onStarted({ chatSessionId: created.chatSessionId, workspaceId: created.workspaceId, title: created.name })}
                    disabled={!created.chatSessionId}
                  />
                </PillRow>
              </div>
            </Card>
          ) : null}
          {failure ? (
            <div role="alert" className={styles.alert}>
              <Chip variant="bad" icon="warning">
                {created ? t("send_failed") : t("create_failed")}
              </Chip>
              <span>{failure}</span>
            </div>
          ) : null}
        </div>
      );
  } else if (phase === "auth") {
    body = null;
  } else {
    body = (
      <PhaseNotice
        phase={phase === "content" ? "loading" : phase}
        machine={machine.name}
        feature={t("title")}
        error={repos.error}
        onRetry={() => void repos.refresh()}
        loadingTitle={t("loading_title")}
      />
    );
  }

  const ready = connected && canCreate && canSend && repo !== undefined && description.trim() !== "" && !starting;
  const footer =
    phase === "content" && gate === "supported" && canCreate && repositories.length > 0 ? (
      <Composer>
        <PillRow>
          <PillButton
            label={created ? t("retry_send") : t("start")}
            variant="primary"
            icon="send"
            disabled={!ready}
            onPress={() => void start()}
          />
        </PillRow>
      </Composer>
    ) : undefined;

  return (
    <Screen header={<NavBar variant="compact" title={t("title")} onBack={onCancel} backLabel={t("cancel")} />} footer={footer}>
      <ConnectionBanner connectionId={id} name={machine.name} onPairAgain={onPairAgain} updatedAt={repos.fetchedAt} />
      {body}
      <BottomSheet open={sheet === "repo"} onClose={() => setSheet(null)} label={t("repository")}>
        <h2 className={styles.sheetTitle}>{t("repository")}</h2>
        <ChoiceList
          label={t("repositories")}
          choices={repositories.map((r) => ({ id: r.id, label: r.name, description: r.base_branch ?? null }))}
          selected={new Set([repo?.id ?? ""])}
          onToggle={(rid) => {
            setRepoId(rid);
            setSheet(null);
          }}
        />
      </BottomSheet>
      <BottomSheet open={sheet === "model"} onClose={() => setSheet(null)} label={t("model")}>
        <h2 className={styles.sheetTitle}>{t("model")}</h2>
        <ChoiceList
          label={t("models")}
          choices={choices.map((c) => ({ id: c.id, label: c.label }))}
          selected={new Set([choice.id])}
          onToggle={(mid) => {
            setModelId(mid);
            setSheet(null);
          }}
        />
      </BottomSheet>
    </Screen>
  );
}
