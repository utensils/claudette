import { useCallback, useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  getReviewSettings,
  setReviewModel,
  setReviewPrompt,
  type ReviewModelIssue,
  type ReviewSettingsInfo,
  type ReviewSettingSource,
} from "../../../services/tauri/reviewSettings";
import { useAppStore } from "../../../stores/useAppStore";
import { PLAIN_TEXT_INPUT_PROPS } from "../../../utils/textInput";
import { useModelRegistry } from "../../chat/useModelRegistry";
import { Button, LoadingLabel } from "../../ui";
import { SearchableSelect } from "../SearchableSelect";
import shared from "../Settings.module.css";
import styles from "./RepoReviewSettings.module.css";
import { insertAtCursor } from "./insertAtCursor";
import {
  decodeReviewModel,
  reviewModelOptions,
  storedReviewModel,
} from "./reviewModelOptions";

/** The variables `build_review_prompt` replaces. */
const VARIABLES = ["{number}", "{title}", "{url}", "{author}", "{branch}", "{base}"];

const PROMPT_SOURCE_KEYS = {
  settings: "repo_review_prompt_source_settings",
  repo: "repo_review_prompt_source_repo",
  default: "repo_review_prompt_source_default",
} as const satisfies Record<ReviewSettingSource, string>;

const MODEL_SOURCE_KEYS = {
  settings: "repo_review_model_source_settings",
  repo: "repo_review_model_source_repo",
  default: "repo_review_model_source_default",
} as const satisfies Record<ReviewSettingSource, string>;

const ISSUE_KEYS = {
  backend_unavailable: "repo_review_issue_backend_unavailable",
  backend_disabled: "repo_review_issue_backend_disabled",
  backend_not_allowed: "repo_review_issue_backend_not_allowed",
  model_not_found: "repo_review_issue_model_not_found",
} as const satisfies Record<ReviewModelIssue["code"], string>;

/** A project's pull request review prompt and model. */
export function RepoReviewSettings({ repoId }: { repoId: string }) {
  // The commands read the local database, so a remote project has none.
  const isRemote = useAppStore((s) =>
    Boolean(s.repositories.find((r) => r.id === repoId)?.remote_connection_id),
  );
  if (isRemote) return null;
  return <ReviewSettingsForm key={repoId} repoId={repoId} />;
}

function ReviewSettingsForm({ repoId }: { repoId: string }) {
  const { t } = useTranslation("settings");
  const registry = useModelRegistry();
  const disable1mContext = useAppStore((s) => s.disable1mContext);
  const promptId = useId();
  const modelLabelId = useId();

  const [settings, setSettings] = useState<ReviewSettingsInfo | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  /** The prompt as typed; `null` while the box shows what is saved. */
  const [draft, setDraft] = useState<string | null>(null);
  const [promptError, setPromptError] = useState<string | null>(null);
  const [modelError, setModelError] = useState<string | null>(null);
  const textarea = useRef<HTMLTextAreaElement>(null);
  /** Until the box has had focus, its cursor is wherever the browser left it. */
  const hasCursor = useRef(false);
  /** The draft last sent, so a second blur doesn't send it again. */
  const sent = useRef<string | null>(null);
  /** The draft Reset threw away; it isn't saved unless the user edits again. */
  const discarded = useRef<string | null>(null);
  /** Writes run one at a time, so the last answer is the newest state. */
  const writes = useRef<Promise<void>>(Promise.resolve());

  const load = useCallback(() => {
    setLoadError(null);
    getReviewSettings(repoId)
      .then(setSettings)
      .catch((e) => setLoadError(String(e)));
  }, [repoId]);
  useEffect(load, [load]);

  // "Edit project prompt" on the project page opens settings here.
  const focused = useAppStore((s) => s.settingsFocus === "review");
  const loaded = settings !== null;
  useEffect(() => {
    if (!focused || !loaded) return;
    textarea.current?.scrollIntoView({ block: "center" });
    textarea.current?.focus();
    useAppStore.getState().clearSettingsFocus();
  }, [focused, loaded]);

  const write = (
    call: () => Promise<ReviewSettingsInfo>,
    onError: (message: string) => void,
    onSaved?: () => void,
  ) => {
    writes.current = writes.current.then(() =>
      call().then(
        (next) => {
          setSettings(next);
          onSaved?.();
        },
        (e) => onError(String(e)),
      ),
    );
  };

  if (!settings) {
    return (
      <div className={shared.fieldGroup}>
        <div className={shared.fieldLabel}>{t("repo_review_title")}</div>
        {loadError ? (
          <>
            <div className={shared.error} role="alert">
              {loadError}
            </div>
            <Button size="sm" onClick={load}>
              {t("repo_review_retry")}
            </Button>
          </>
        ) : (
          <LoadingLabel />
        )}
      </div>
    );
  }

  const fallback = settings.without_user;
  const text = draft ?? settings.prompt.text;
  const repoPromptOverridden =
    settings.prompt.source === "settings" && fallback.prompt.source === "repo";

  const savePrompt = () => {
    if (draft === null || draft === discarded.current) return;
    if (draft === (sent.current ?? settings.prompt.text)) {
      if (sent.current === null) setDraft(null);
      return;
    }
    const submitted = draft;
    // Blank, or the fallback typed back, means "no prompt of my own".
    const own =
      submitted.trim() === "" || submitted.trim() === fallback.prompt.text.trim()
        ? null
        : submitted;
    sent.current = submitted;
    setPromptError(null);
    write(
      () => setReviewPrompt(repoId, own),
      (message) => {
        sent.current = null;
        setPromptError(message);
      },
      () => {
        setPromptError(null);
        if (sent.current === submitted) sent.current = null;
        setDraft((current) => (current === submitted ? null : current));
      },
    );
  };

  const resetPrompt = (button: HTMLButtonElement) => {
    const dropped = draft;
    discarded.current = dropped;
    sent.current = null;
    setPromptError(null);
    write(
      () => setReviewPrompt(repoId, null),
      setPromptError,
      () => {
        setPromptError(null);
        setDraft((current) => (current === dropped ? null : current));
        // The button is about to disable itself, which would drop focus.
        const focused = document.activeElement;
        if (focused === button || focused === document.body) {
          textarea.current?.focus();
        }
      },
    );
  };

  const edit = (value: string) => {
    discarded.current = null;
    setDraft(value);
  };

  const insert = (variable: string) => {
    const field = textarea.current;
    if (!field) return;
    if (!hasCursor.current) {
      field.setSelectionRange(field.value.length, field.value.length);
    }
    insertAtCursor(field, variable, edit);
  };

  const models = reviewModelOptions(registry, disable1mContext);
  const stored = storedReviewModel(registry, settings.model);
  const own = settings.model.source === "settings" ? stored : null;
  if (own && !models.some((o) => o.value === own.value)) {
    models.unshift({
      value: own.value,
      label: own.label ?? t("repo_review_model_unlisted", { model: own.model }),
    });
  }
  const repoModel = storedReviewModel(registry, fallback.model);
  const defaultLabel = repoModel
    ? t("repo_review_model_default_repo", {
        model: repoModel.label ?? repoModel.model,
      })
    : t("repo_review_model_default");

  const chooseModel = (value: string) => {
    const choice = decodeReviewModel(registry, value);
    // The unlisted entry for the stored model: nothing to change.
    if (value !== "" && !choice) return;
    setModelError(null);
    write(
      () =>
        setReviewModel(repoId, choice?.model ?? null, choice?.backendId ?? null),
      setModelError,
      () => setModelError(null),
    );
  };

  return (
    <div className={shared.fieldGroup}>
      <div className={shared.fieldLabel}>{t("repo_review_title")}</div>
      {settings.config_problems.map((problem) => (
        <div key={problem} className={shared.error} role="status">
          {problem}
        </div>
      ))}

      <div className={styles.promptHeader}>
        <label className={shared.overriddenLabel} htmlFor={promptId}>
          {t("repo_review_prompt")}
        </label>
        <Button
          size="sm"
          variant="ghost"
          disabled={settings.prompt.source !== "settings" && draft === null}
          // Keeps the textarea from saving the text this is about to discard.
          onMouseDown={(e) => e.preventDefault()}
          onClick={(e) => resetPrompt(e.currentTarget)}
        >
          {t(
            fallback.prompt.source === "repo"
              ? "repo_review_reset_repo"
              : "repo_review_reset_default",
          )}
        </Button>
      </div>
      <div className={shared.overrideNotice} data-testid="review-prompt-source">
        {t(PROMPT_SOURCE_KEYS[settings.prompt.source])}
        {draft !== null && draft !== settings.prompt.text && (
          <> {t("repo_review_unsaved")}</>
        )}
      </div>
      {repoPromptOverridden && (
        <div>
          <div className={shared.overriddenLabel}>{t("repo_from_config")}</div>
          <pre className={shared.readOnlyPre}>{fallback.prompt.text}</pre>
        </div>
      )}
      <textarea
        id={promptId}
        ref={textarea}
        className={shared.textarea}
        value={text}
        onChange={(e) => edit(e.target.value)}
        onFocus={() => (hasCursor.current = true)}
        onBlur={savePrompt}
        rows={9}
        {...PLAIN_TEXT_INPUT_PROPS}
      />
      {promptError && (
        <div className={shared.error} role="alert">
          {t("repo_review_save_failed", { error: promptError })}
        </div>
      )}
      <div className={styles.insertRow}>
        <span className={shared.fieldHint}>{t("repo_review_insert")}</span>
        {VARIABLES.map((variable) => (
          <Button
            key={variable}
            size="sm"
            className={styles.variable}
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => insert(variable)}
          >
            {variable}
          </Button>
        ))}
      </div>
      <div className={shared.fieldHint}>{t("repo_review_prompt_hint")}</div>

      <div className={styles.pair}>
        <div className={styles.model}>
          <div id={modelLabelId} className={shared.overriddenLabel}>
            {t("repo_review_model")}
          </div>
          <SearchableSelect
            options={models}
            value={own?.value ?? ""}
            onChange={chooseModel}
            autoOption={{ value: "", label: defaultLabel }}
            ariaLabelledBy={modelLabelId}
          />
          <div className={shared.fieldHint}>
            {t(MODEL_SOURCE_KEYS[settings.model.source])}
          </div>
          {settings.model_issue && (
            <div className={shared.error} role="status">
              {t(
                // With no backend chosen, the command names it "default".
                settings.model_issue.code === "backend_unavailable" &&
                  !settings.model.backend_id &&
                  settings.model_issue.backend === "default"
                  ? "repo_review_issue_default_unavailable"
                  : ISSUE_KEYS[settings.model_issue.code],
                { backend: settings.model_issue.backend },
              )}
            </div>
          )}
          {modelError && (
            <div className={shared.error} role="alert">
              {t("repo_review_save_failed", { error: modelError })}
            </div>
          )}
        </div>
        <div className={styles.permission}>
          <div className={shared.overriddenLabel}>
            {t("repo_review_permissions")}
          </div>
          <div className={styles.value}>{t("repo_review_permission_review")}</div>
        </div>
      </div>

      <div className={styles.rules}>
        <div className={shared.fieldHint}>{t("repo_review_rules_hint")}</div>
        <details>
          <summary>{t("repo_review_rules_summary")}</summary>
          <pre className={shared.readOnlyPre}>{settings.session_rules}</pre>
        </details>
      </div>
    </div>
  );
}
