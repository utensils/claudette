import { useId } from "react";
import { useTranslation } from "react-i18next";
import type { PromptSource } from "../../../types/factory";
import {
  APPEND_BUILTIN_PREFIX,
  PROMPT_MODES,
  promptMode,
  promptValue,
  setPromptMode,
  setPromptValue,
  type PromptMode,
} from "./recipeModel";
import styles from "./RecipeEditor.module.css";

interface PromptSourceEditorProps {
  prompt: PromptSource;
  onChange: (next: PromptSource) => void;
  builtins: readonly string[];
  skills: readonly string[];
  /** `data-field` prefix, e.g. `review.prompt` or `review.merge.prompt`. */
  field: string;
  /** What "default" means here, shown under the source picker. */
  defaultHint: string;
  /** Problems with this prompt, already localized. */
  messages: readonly string[];
  onPreview?: () => void;
  previewLabel?: string;
  /** What the "default" source is called (a reviewer's reads "Same as role"). */
  defaultLabel?: string;
  /** Show the "append" box. A reviewer's own prompt leaves it out. */
  showAppend?: boolean;
  /** The sources to offer. A bot leaves out "default": it has no role to take one from. */
  modes?: readonly PromptMode[];
  /** Replaces the hint under the inline text, which speaks of factory tasks. */
  inlineHint?: string;
}

/**
 * Where a role's brief comes from: the kind's built-in default, a named
 * built-in brief, a skill, a slash command or inline text, plus text
 * appended after it. Skill and command names are suggested from the
 * repository's discovered skills and commands; a name it does not know is
 * an error the backend reports (D15).
 */
export function PromptSourceEditor({
  prompt,
  onChange,
  builtins,
  skills,
  field,
  defaultHint,
  messages,
  onPreview,
  previewLabel,
  defaultLabel,
  showAppend = true,
  modes = PROMPT_MODES,
  inlineHint,
}: PromptSourceEditorProps) {
  const { t } = useTranslation("factoryRecipe");
  const id = useId();
  const mode = promptMode(prompt);
  const value = promptValue(prompt);
  const listId = `${id}-names`;

  return (
    <div className={styles.promptEditor} data-prompt={field}>
      <div className={styles.row}>
        <div className={styles.agentField}>
          <label className={styles.fieldLabel} htmlFor={`${id}-mode`}>
            {t("prompt.source")}
          </label>
          <select
            id={`${id}-mode`}
            className={styles.select}
            data-field={`${field}.mode`}
            value={mode}
            onChange={(e) => onChange(setPromptMode(prompt, e.target.value as PromptMode))}
          >
            {modes.map((m) => (
              <option key={m} value={m}>
                {m === "default" && defaultLabel ? defaultLabel : t(`prompt.mode_${m}`)}
              </option>
            ))}
          </select>
        </div>
        {mode === "builtin" && (
          <div className={styles.agentField}>
            <label className={styles.fieldLabel} htmlFor={`${id}-builtin`}>
              {t("prompt.builtin")}
            </label>
            <select
              id={`${id}-builtin`}
              className={styles.select}
              data-field={`${field}.builtin`}
              value={value}
              onChange={(e) => onChange(setPromptValue(prompt, "builtin", e.target.value))}
            >
              <option value="">{t("prompt.builtin_choose")}</option>
              {builtins.map((b) => (
                <option key={b} value={b}>
                  {b}
                </option>
              ))}
              {value !== "" && !builtins.includes(value) && <option value={value}>{value}</option>}
            </select>
          </div>
        )}
        {(mode === "skill" || mode === "command") && (
          <div className={styles.agentField}>
            <label className={styles.fieldLabel} htmlFor={`${id}-name`}>
              {t(mode === "skill" ? "prompt.skill" : "prompt.command")}
            </label>
            <input
              id={`${id}-name`}
              className={styles.input}
              data-field={`${field}.${mode}`}
              list={listId}
              value={value}
              placeholder={t("prompt.name_placeholder")}
              onChange={(e) => onChange(setPromptValue(prompt, mode, e.target.value))}
            />
            <datalist id={listId}>
              {skills.map((s) => (
                <option key={s} value={s} />
              ))}
            </datalist>
          </div>
        )}
      </div>
      {mode === "default" && <p className={styles.hint}>{defaultHint}</p>}
      {mode === "inline" && (
        <div>
          <label className={styles.fieldLabel} htmlFor={`${id}-inline`}>
            {t("prompt.inline")}
          </label>
          <textarea
            id={`${id}-inline`}
            className={styles.textarea}
            data-field={`${field}.inline`}
            rows={6}
            value={value}
            onChange={(e) => onChange(setPromptValue(prompt, "inline", e.target.value))}
          />
          <p className={styles.hint}>{inlineHint ?? t("prompt.inline_hint", { vars: "{{task_title}}, {{branch}}" })}</p>
        </div>
      )}
      {showAppend && (
      <div>
        <label className={styles.fieldLabel} htmlFor={`${id}-append`}>
          {t("prompt.append")}
        </label>
        <textarea
          id={`${id}-append`}
          className={styles.textarea}
          data-field={`${field}.append`}
          rows={2}
          value={prompt.append ?? ""}
          onChange={(e) => onChange({ ...prompt, append: e.target.value === "" ? null : e.target.value })}
        />
        <p className={styles.hint}>{t("prompt.append_hint", { prefix: APPEND_BUILTIN_PREFIX })}</p>
      </div>
      )}
      {messages.map((m) => (
        <p key={m} className={styles.issue} role="alert">
          {m}
        </p>
      ))}
      {onPreview && (
        <div>
          <button type="button" className={styles.btn} data-field={`${field}.preview`} onClick={onPreview}>
            {previewLabel ?? t("preview.button")}
          </button>
        </div>
      )}
    </div>
  );
}
