import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import {
  getReviewSettings,
  type ReviewModelIssue,
  type ReviewSettingsInfo,
  type ReviewSettingSource,
} from "../../services/tauri/reviewSettings";
import { getAppSetting } from "../../services/tauri/settings";
import { useAppStore } from "../../stores/useAppStore";
import type { ReviewLaunchArgs } from "../../stores/slices/reviewLaunchSlice";
import type { PullRequest } from "../../types/plugin";
import { PLAIN_TEXT_INPUT_PROPS } from "../../utils/textInput";
import { viewportLayoutSize, viewportToFixed } from "../../utils/zoom";
import { isEffortSupported } from "../chat/modelCapabilities";
import { getReasoningLevels, reasoningVariantForModel } from "../chat/reasoningControls";
import { useModelRegistry } from "../chat/useModelRegistry";
import { SearchableSelect } from "../settings/SearchableSelect";
import { defaultOf } from "../settings/registry";
import {
  decodeReviewModel,
  reviewModelOptions,
  storedReviewModel,
} from "../settings/sections/reviewModelOptions";
import { Button } from "../ui";
import styles from "./ReviewControls.module.css";

const PROMPT_KEYS = {
  settings: "pr_ws_prompt_settings",
  repo: "pr_ws_prompt_repo",
  default: "pr_ws_prompt_default",
} as const satisfies Record<ReviewSettingSource, string>;

const ISSUE_KEYS = {
  backend_unavailable: "repo_review_issue_backend_unavailable",
  backend_disabled: "repo_review_issue_backend_disabled",
  backend_not_allowed: "repo_review_issue_backend_not_allowed",
  model_not_found: "repo_review_issue_model_not_found",
} as const satisfies Record<ReviewModelIssue["code"], string>;

/** Gap to the button and to the window's edges. */
const GAP = 4;
const MARGIN = 8;
/** The model list's search box and borders, above and around its rows. */
const LIST_CHROME = 48;
const MIN_LIST = 80;

const FOCUSABLE = "button:not(:disabled), textarea, select, input";

interface Position {
  left: number;
  top: number;
  maxHeight: number;
}

/** Below the button, or above it when there is more room there; always inside
 *  the window. */
export function panelPosition(
  anchor: { top: number; bottom: number; right: number },
  size: { width: number; height: number },
  viewport: { width: number; height: number },
): Position {
  const below = viewport.height - anchor.bottom - GAP - MARGIN;
  const above = anchor.top - GAP - MARGIN;
  const up = size.height > below && above > below;
  const maxHeight = Math.max(120, up ? above : below);
  const height = Math.min(size.height, maxHeight);
  return {
    left: Math.max(MARGIN, Math.min(anchor.right - size.width, viewport.width - size.width - MARGIN)),
    top: up ? Math.max(MARGIN, anchor.top - GAP - height) : anchor.bottom + GAP,
    maxHeight,
  };
}

export interface ReviewOptionsPanelProps {
  id: string;
  repoId: string;
  pr: Pick<PullRequest, "number" | "title">;
  /** The button that opened the panel. */
  anchor: HTMLElement;
  /** `returnFocus` is false when the user moved elsewhere on their own. */
  onClose: (returnFocus: boolean) => void;
  onStart: (args: ReviewLaunchArgs) => void;
}

/** Model, effort and a note for one review only. */
export function ReviewOptionsPanel({
  id,
  repoId,
  pr,
  anchor,
  onClose,
  onStart,
}: ReviewOptionsPanelProps) {
  const { t } = useTranslation();
  const { t: tSettings } = useTranslation("settings");
  const registry = useModelRegistry();
  const disable1mContext = useAppStore((s) => s.disable1mContext);
  const openSettings = useAppStore((s) => s.openSettings);
  const titleId = useId();
  const modelId = useId();
  const effortId = useId();
  const noteId = useId();
  const panel = useRef<HTMLDivElement>(null);
  const body = useRef<HTMLDivElement>(null);

  const [settings, setSettings] = useState<ReviewSettingsInfo | null>(null);
  const [settingsError, setSettingsError] = useState<string | null>(null);
  /** The app's default, which a review uses when nothing else names a model. */
  const [appDefault, setAppDefault] = useState(() => ({
    model: defaultOf("default_model"),
    backend: defaultOf("default_agent_backend"),
  }));
  const [modelValue, setModelValue] = useState("");
  const [effort, setEffort] = useState("");
  const [note, setNote] = useState("");
  const [position, setPosition] = useState<
    (Position & { overflowY: "auto" | "visible"; "--review-list-max": string }) | null
  >(null);

  useEffect(() => {
    let live = true;
    getReviewSettings(repoId).then(
      (next) => live && setSettings(next),
      (e) => live && setSettingsError(String(e)),
    );
    Promise.all([getAppSetting("default_model"), getAppSetting("default_agent_backend")]).then(
      ([model, backend]) =>
        live &&
        setAppDefault((current) => ({
          model: model || current.model,
          backend: backend || current.backend,
        })),
      () => {},
    );
    return () => {
      live = false;
    };
  }, [repoId]);

  // Measured after every render: the content grows when the settings arrive.
  const place = () => {
    const el = panel.current;
    if (!el) return;
    const rect = anchor.getBoundingClientRect();
    const topRight = viewportToFixed(rect.right, rect.top);
    const bottom = viewportToFixed(rect.right, rect.bottom).y;
    // The body, not the panel's scroll height: an open model list hangs out of
    // the panel and must not move it. Plus the border.
    const height = (body.current?.offsetHeight ?? 0) + 2;
    const placed = panelPosition(
      { top: topRight.y, bottom, right: topRight.x },
      { width: el.offsetWidth, height },
      viewportLayoutSize(),
    );
    // The model list opens below its button: keep it inside the window.
    const select = el.querySelector<HTMLElement>('[aria-haspopup="listbox"]')?.parentElement;
    const listTop = placed.top + (select ? select.offsetTop + select.offsetHeight : 0);
    const listMax = Math.max(
      MIN_LIST,
      viewportLayoutSize().height - listTop - LIST_CHROME - MARGIN,
    );
    // Clip only when it has to scroll, or the model list is cut off.
    const next = {
      ...placed,
      overflowY: height > placed.maxHeight ? "auto" : "visible",
      "--review-list-max": `${listMax}px`,
    } as const;
    setPosition((prev) =>
      prev &&
      prev.left === next.left &&
      prev.top === next.top &&
      prev.maxHeight === next.maxHeight &&
      prev.overflowY === next.overflowY &&
      prev["--review-list-max"] === next["--review-list-max"]
        ? prev
        : next,
    );
  };
  useLayoutEffect(place);
  const placeRef = useRef(place);
  placeRef.current = place;

  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  useEffect(() => {
    const move = () => placeRef.current();
    const outside = (e: MouseEvent) => {
      const target = e.target as Node;
      if (panel.current?.contains(target) || anchor.contains(target)) return;
      closeRef.current(false);
    };
    window.addEventListener("resize", move);
    window.addEventListener("scroll", move, true);
    document.addEventListener("mousedown", outside);
    return () => {
      window.removeEventListener("resize", move);
      window.removeEventListener("scroll", move, true);
      document.removeEventListener("mousedown", outside);
    };
  }, [anchor]);

  // Only once placed: a real browser can't focus a hidden element.
  const placed = position !== null;
  useEffect(() => {
    if (placed) panel.current?.querySelector<HTMLElement>(FOCUSABLE)?.focus();
  }, [placed]);

  const options = reviewModelOptions(registry, disable1mContext);
  const choice = decodeReviewModel(registry, modelValue);
  const saved = settings ? storedReviewModel(registry, settings.model) : null;
  const defaultLabel = saved
    ? t("pr_ws_model_default_named", { model: saved.label ?? saved.model })
    : t("pr_ws_model_default");

  // What the review would run on, to know which effort levels it takes.
  const model = choice?.model ?? settings?.model.model ?? appDefault.model;
  const backend =
    choice?.backendId ?? (settings?.model.model ? settings.model.backend_id : appDefault.backend);
  const entry = registry.find(
    (m) => m.id === model && (!backend || (m.providerId ?? "anthropic") === backend),
  );
  const supportsEffort = entry?.supportsEffort ?? isEffortSupported(model);
  const levels = supportsEffort
    ? getReasoningLevels(model, reasoningVariantForModel(entry)).filter((l) => l.id !== "auto")
    : [];
  const effortValue = levels.some((l) => l.id === effort) ? effort : "";

  const start = () => {
    onStart({
      repoId,
      number: pr.number,
      ...(choice && { model: choice.model, backendId: choice.backendId }),
      ...(effortValue && { effort: effortValue }),
      ...(note.trim() && { note }),
    });
  };

  const onKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    // The model list handles its own Escape first.
    if (e.key === "Escape" && !e.defaultPrevented) {
      e.preventDefault();
      e.stopPropagation();
      onClose(true);
      return;
    }
    if (e.key !== "Tab") return;
    // The panel sits at the end of the document, so tabbing off either end
    // goes back to the button that opened it.
    const items = Array.from(e.currentTarget.querySelectorAll<HTMLElement>(FOCUSABLE));
    const edge = e.shiftKey ? items[0] : items[items.length - 1];
    if (document.activeElement === edge) {
      e.preventDefault();
      onClose(true);
    }
  };

  return createPortal(
    <div
      id={id}
      ref={panel}
      className={styles.panel}
      role="dialog"
      aria-labelledby={titleId}
      style={position ?? { visibility: "hidden", left: 0, top: 0 }}
      onKeyDown={onKeyDown}
      // Portal events bubble to the row, which has its own right-click menu.
      onContextMenu={(e) => e.stopPropagation()}
    >
      <div ref={body} className={styles.panelBody}>
        <div>
          <div id={titleId} className={styles.panelTitle}>
            {t("pr_ws_panel_title", { number: pr.number })}
          </div>
          <div className={styles.sub} dir="auto">
            {pr.title}
          </div>
        </div>
        <div className={styles.field}>
          <span id={modelId} className={styles.fieldLabel}>
            {t("pr_ws_model")}
          </span>
          <SearchableSelect
            options={options}
            value={modelValue}
            onChange={setModelValue}
            autoOption={{ value: "", label: defaultLabel }}
            ariaLabelledBy={modelId}
          />
          {!choice && settings?.model_issue && (
            <span className={styles.error} role="status">
              {tSettings(ISSUE_KEYS[settings.model_issue.code], {
                backend: settings.model_issue.backend,
              })}
            </span>
          )}
        </div>
        {levels.length > 0 && (
          <div className={styles.field}>
            <label className={styles.fieldLabel} htmlFor={effortId}>
              {t("pr_ws_effort")}
            </label>
            <select
              id={effortId}
              className={styles.input}
              value={effortValue}
              onChange={(e) => setEffort(e.target.value)}
            >
              <option value="">{t("pr_ws_effort_default")}</option>
              {levels.map((level) => (
                <option key={level.id} value={level.id}>
                  {level.label}
                </option>
              ))}
            </select>
          </div>
        )}
        <div className={styles.field}>
          <label className={styles.fieldLabel} htmlFor={noteId}>
            {t("pr_ws_note")}
          </label>
          <textarea
            id={noteId}
            className={styles.input}
            rows={3}
            value={note}
            onChange={(e) => setNote(e.target.value)}
            {...PLAIN_TEXT_INPUT_PROPS}
          />
        </div>
        {settings && <div className={styles.sub}>{t(PROMPT_KEYS[settings.prompt.source])}</div>}
        {settingsError && (
          <div className={styles.error} role="alert">
            {t("pr_ws_settings_error", { error: settingsError })}
          </div>
        )}
        <div className={styles.panelFooter}>
          <button
            type="button"
            className={styles.textButton}
            onClick={() => {
              onClose(false);
              openSettings(`repo:${repoId}`, "review");
            }}
          >
            {t("pr_ws_edit_prompt")}
          </button>
          <Button variant="primary" onClick={start}>
            {t("pr_ws_start")}
          </Button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
