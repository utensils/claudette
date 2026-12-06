import { useCallback, useEffect, useRef, useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import type { SlashCommand } from "../../../services/tauri";
import { useSettingsOverlay } from "../../../hooks/useSettingsOverlay";
import { useSlashAutocomplete } from "../../../hooks/useSlashAutocomplete";
import { PLAIN_TEXT_INPUT_PROPS } from "../../../utils/textInput";
import { SlashCommandPicker } from "../../chat/SlashCommandPicker";
import { Button, SegmentedControl, Surface } from "../../ui";
import { PinnedPromptModelPicker } from "./PinnedPromptLaunchControls";
import {
  decodeTri,
  encodeTri,
  fieldsEqual,
  validateFields,
  type FieldError,
  type PromptFields,
  type TriKey,
} from "./pinnedPromptModel";
import styles from "./PinnedPromptEditor.module.css";

export type EditorScope = "global" | "repo";

interface PinnedPromptEditorProps {
  /** `draft` is a new prompt that has not been created yet. */
  mode: "saved" | "draft";
  /** Persisted fields (saved) or the empty starting point (draft). */
  initial: PromptFields;
  /** Other prompts' names in the same scope, for the uniqueness check. */
  takenNames: ReadonlySet<string>;
  slashCommands: SlashCommand[];
  /** Behaviour summary under the composer preview. */
  summary: string;
  scope: EditorScope;
  /** Scope choices; the select is editable only for drafts. */
  scopeOptions: { value: EditorScope; label: string }[];
  onScopeChange?: (scope: EditorScope) => void;
  /** Persist; resolves to an error message or null. */
  onSave: (fields: PromptFields) => Promise<string | null>;
  onDelete: () => void;
  onDuplicate?: () => void;
  onDiscard?: () => void;
}

const ERROR_KEYS = {
  name_required: "pinned_prompts_error_name_required",
  name_unique: "pinned_prompts_error_name_unique",
  prompt_required: "pinned_prompts_error_prompt_required",
} as const satisfies Record<FieldError, string>;

/**
 * Right-hand pane: edits one pinned prompt. Text fields commit on blur or
 * Cmd/Ctrl+Enter; segmented controls and the model select commit at once.
 * Nothing invalid is ever persisted. Escape drops unsaved text.
 */
export function PinnedPromptEditor({
  mode,
  initial,
  takenNames,
  slashCommands,
  summary,
  scope,
  scopeOptions,
  onScopeChange,
  onSave,
  onDelete,
  onDuplicate,
  onDiscard,
}: PinnedPromptEditorProps) {
  const { t } = useTranslation("settings");
  const [fields, setFields] = useState<PromptFields>(initial);
  const [error, setError] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [cursorPos, setCursorPos] = useState(0);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const keepRef = useRef<HTMLButtonElement>(null);

  const dirty = !fieldsEqual(fields, initial);
  // A scope select is only worth showing when there is something to choose.
  const scopeEditable = mode === "draft" && !!onScopeChange && scopeOptions.length > 1;
  useSettingsOverlay(confirmDelete || (mode === "saved" && dirty));

  useEffect(() => {
    if (confirmDelete) keepRef.current?.focus();
  }, [confirmDelete]);

  // Saves are serialised: one create or update in flight at a time. Edits made
  // while one runs are picked up by the next link in the chain, which saves
  // the freshest fields (as an update, once a draft has been created). The
  // refs let a queued save see the latest props and edits when it finally runs.
  const latest = useRef(fields);
  const live = useRef({ mode, takenNames, onSave });
  live.current = { mode, takenNames, onSave };
  const lastSaved = useRef<PromptFields | null>(mode === "saved" ? initial : null);
  const queue = useRef<Promise<void>>(Promise.resolve());

  const flush = useCallback(() => {
    queue.current = queue.current.then(async () => {
      const next = latest.current;
      const current = live.current;
      const invalid = validateFields(next, current.takenNames);
      if (invalid) {
        // A draft is allowed to be incomplete; only a clash is worth flagging.
        if (current.mode === "saved" || invalid === "name_unique") setError(t(ERROR_KEYS[invalid]));
        return;
      }
      setError(null);
      if (lastSaved.current && fieldsEqual(next, lastSaved.current)) return;
      try {
        const message = await current.onSave(next);
        if (message) setError(message);
        else lastSaved.current = next;
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      }
    });
  }, [t]);

  const change = (patch: Partial<PromptFields>, immediate: boolean) => {
    const next = { ...latest.current, ...patch };
    latest.current = next;
    setFields(next);
    if (immediate) flush();
  };

  const onSlashInsert = useCallback((replacement: string, start: number, end: number) => {
    const text = latest.current.prompt;
    const body = text.slice(0, start) + replacement + text.slice(end);
    latest.current = { ...latest.current, prompt: body };
    setFields(latest.current);
    const caret = start + replacement.length;
    setCursorPos(caret);
    requestAnimationFrame(() => {
      const ta = textareaRef.current;
      if (ta) {
        ta.selectionStart = ta.selectionEnd = caret;
        ta.focus();
      }
    });
  }, []);

  const slash = useSlashAutocomplete({
    value: fields.prompt,
    cursorPosition: cursorPos,
    commands: slashCommands,
    onInsert: onSlashInsert,
  });

  const saveCancelKey = (e: KeyboardEvent): boolean => {
    if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      flush();
      return true;
    }
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      if (mode === "draft" && !dirty) onDiscard?.();
      else {
        latest.current = initial;
        setFields(initial);
        setError(null);
      }
      return true;
    }
    return false;
  };

  const onBodyKeyDown = (e: KeyboardEvent) => {
    if (slash.handleKeyDown(e)) {
      e.preventDefault();
      return;
    }
    saveCancelKey(e);
  };

  const tri = (key: "plan_mode" | "fast_mode" | "thinking_enabled" | "chrome_enabled", label: string) => (
    <div className={styles.overrideRow}>
      <span className={styles.overrideName}>{label}</span>
      <SegmentedControl<TriKey>
        size="sm"
        aria-label={label}
        value={encodeTri(fields[key])}
        onChange={(v) => change({ [key]: decodeTri(v) }, true)}
        options={[
          { value: "inherit", label: t("pinned_prompts_override_inherit") },
          { value: "on", label: t("pinned_prompts_override_on") },
          { value: "off", label: t("pinned_prompts_override_off") },
        ]}
      />
    </div>
  );

  return (
    <Surface level={2} as="section" aria-label={t("pinned_prompts_editor_label")} className={styles.editor}>
      <div className={styles.preview}>
        <span className={styles.previewLabel}>{t("pinned_prompts_preview_label")}</span>
        <span className={styles.pill}>{fields.display_name.trim() || t("pinned_prompts_display_name_label")}</span>
        <span className={styles.summary}>{summary}</span>
      </div>

      <div className={styles.body}>
        <div className={styles.twoUp}>
          <div className={styles.field} style={{ flex: "2 1 220px" }}>
            <label htmlFor="pinned-name" className={styles.fieldLabel}>
              {t("pinned_prompts_name")}
            </label>
            <input
              id="pinned-name"
              className={error && !fields.display_name.trim() ? styles.inputError : styles.input}
              value={fields.display_name}
              onChange={(e) => change({ display_name: e.target.value }, false)}
              onBlur={flush}
              onKeyDown={saveCancelKey}
              placeholder={t("pinned_prompts_display_name_placeholder")}
              aria-label={t("pinned_prompts_display_name_label")}
              autoFocus={mode === "draft"}
              {...PLAIN_TEXT_INPUT_PROPS}
            />
          </div>
          <div className={styles.field} style={{ flex: "1 1 160px" }}>
            <label
              {...(scopeEditable ? { htmlFor: "pinned-scope" } : {})}
              className={styles.fieldLabel}
            >
              {t("pinned_prompts_available_in")}
            </label>
            {scopeEditable ? (
              <select
                id="pinned-scope"
                className={styles.input}
                value={scope}
                onChange={(e) => onScopeChange?.(e.target.value === "repo" ? "repo" : "global")}
              >
                {scopeOptions.map((o) => (
                  <option key={o.value} value={o.value}>
                    {o.label}
                  </option>
                ))}
              </select>
            ) : (
              <>
                <span id="pinned-scope" className={styles.staticValue}>
                  {scopeOptions.find((o) => o.value === scope)?.label ?? scope}
                </span>
                {scopeOptions.length <= 1 && (
                  <span className={styles.hint}>{t("pinned_prompts_scope_static_hint")}</span>
                )}
              </>
            )}
          </div>
        </div>

        <div className={styles.field}>
          <label htmlFor="pinned-body" className={styles.fieldLabel}>
            {t("pinned_prompts_prompt_label")}
          </label>
          <div className={styles.textareaWrapper}>
            <textarea
              id="pinned-body"
              ref={textareaRef}
              className={styles.textarea}
              rows={4}
              value={fields.prompt}
              onChange={(e) => {
                change({ prompt: e.target.value }, false);
                setCursorPos(e.target.selectionStart);
              }}
              onSelect={(e) => setCursorPos(e.currentTarget.selectionStart)}
              onBlur={flush}
              onKeyDown={onBodyKeyDown}
              placeholder={t("pinned_prompts_prompt_placeholder")}
              aria-label={t("pinned_prompts_prompt_label")}
              {...PLAIN_TEXT_INPUT_PROPS}
            />
            {slash.showPicker && (
              <SlashCommandPicker
                commands={slash.filteredCommands}
                selectedIndex={slash.selectedIndex}
                onSelect={slash.selectCommand}
                onHover={slash.setSelectedIndex}
                placement="below"
              />
            )}
          </div>
          <span className={styles.hint}>{t("pinned_prompts_prompt_hint")}</span>
        </div>

        <div className={styles.twoUp}>
          <div className={styles.field} style={{ flex: "1 1 200px" }}>
            <span className={styles.fieldLabel}>{t("pinned_prompts_when_clicked")}</span>
            <SegmentedControl<"insert" | "send">
              aria-label={t("pinned_prompts_when_clicked")}
              value={fields.auto_send ? "send" : "insert"}
              onChange={(v) => change({ auto_send: v === "send" }, true)}
              options={[
                { value: "insert", label: t("pinned_prompts_when_insert") },
                { value: "send", label: t("pinned_prompts_when_send") },
              ]}
            />
          </div>
          <div className={styles.field} style={{ flex: "1 1 200px" }}>
            <span className={styles.fieldLabel}>{t("pinned_prompts_runs_in")}</span>
            <SegmentedControl<"here" | "new">
              aria-label={t("pinned_prompts_runs_in")}
              value={fields.new_session ? "new" : "here"}
              onChange={(v) => change({ new_session: v === "new" }, true)}
              options={[
                { value: "here", label: t("pinned_prompts_runs_this_chat") },
                { value: "new", label: t("pinned_prompts_runs_new_chat") },
              ]}
            />
          </div>
        </div>

        <div className={styles.field}>
          <span className={styles.fieldLabel}>{t("pinned_prompts_before_it_runs")}</span>
          <div className={styles.overrides}>
            <div className={styles.overrideRow}>
              <span className={styles.overrideName}>{t("pinned_prompts_launch_model")}</span>
              <PinnedPromptModelPicker
                value={{
                  new_session: fields.new_session,
                  model: fields.model,
                  model_provider: fields.model_provider,
                }}
                onChange={(next) => change({ model: next.model, model_provider: next.model_provider }, true)}
              />
            </div>
            {tri("plan_mode", t("pinned_prompts_override_plan_mode"))}
            {tri("fast_mode", t("pinned_prompts_override_fast_mode"))}
            {tri("thinking_enabled", t("pinned_prompts_override_thinking"))}
            {tri("chrome_enabled", t("pinned_prompts_override_chrome"))}
          </div>
          <span className={styles.hint}>{t("pinned_prompts_inherit_hint")}</span>
        </div>

        {error && (
          <div className={styles.error} role="alert">
            {error}
          </div>
        )}
        {mode === "draft" && <div className={styles.hint}>{t("pinned_prompts_unsaved_draft")}</div>}
      </div>

      {confirmDelete ? (
        <div
          className={styles.confirm}
          onKeyDown={(e) => {
            if (e.key !== "Escape") return;
            e.preventDefault();
            e.stopPropagation();
            setConfirmDelete(false);
          }}
        >
          <div className={styles.confirmCopy}>
            <div className={styles.confirmTitle}>{t("pinned_prompts_confirm_delete_title")}</div>
            <div className={styles.hint}>{t("pinned_prompts_confirm_delete_subtitle")}</div>
          </div>
          <Button ref={keepRef} variant="secondary" onClick={() => setConfirmDelete(false)}>
            {t("pinned_prompts_keep")}
          </Button>
          <Button variant="destructive" onClick={onDelete}>
            {t("pinned_prompts_delete_prompt")}
          </Button>
        </div>
      ) : (
        <div className={styles.footer}>
          <Button
            variant="destructive"
            onClick={() => (mode === "draft" ? onDiscard?.() : setConfirmDelete(true))}
          >
            {mode === "draft" ? t("pinned_prompts_cancel_draft") : t("pinned_prompts_delete_prompt")}
          </Button>
          {mode === "saved" && onDuplicate && (
            <Button variant="secondary" onClick={onDuplicate}>
              {t("pinned_prompts_duplicate")}
            </Button>
          )}
          <span className={styles.autosave}>{t("pinned_prompts_autosave")}</span>
        </div>
      )}
    </Surface>
  );
}
