import { useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { createBot, updateBot } from "../../../services/tauri";
import { useSettingsLeaveGuard } from "../../../hooks/useSettingsLeaveGuard";
import { useUnsavedEditor } from "../../../hooks/useUnsavedEditor";
import type { Bot, BotIssue, BotPermission } from "../../../types/bots";
import type { RecipeAgent } from "../../../types/factory";
import { factoryErrorCode, factoryErrorMessage } from "../../../utils/factoryError";
import { useModelRegistry } from "../../chat/useModelRegistry";
import { AgentRow } from "../../factory/recipe/AgentRow";
import { PromptSourceEditor } from "../../factory/recipe/PromptSourceEditor";
import { emptyAgent, parseTimeout } from "../../factory/recipe/recipeModel";
import { useRecipeCatalog } from "../../factory/recipe/useRecipeCatalog";
import { Button } from "../../ui";
import settings from "../Settings.module.css";
import { BotAccessField } from "./BotAccessField";
import { BotPictureField } from "./BotPictureField";
import { FieldMessage } from "./FieldMessage";
import {
  ANSWER_FORMATS,
  DEFAULT_TIMEOUT_MINUTES,
  INSTRUCTION_MODES,
  PERMISSIONS,
  commandWarning,
  draftProblems,
  handleKey,
  needsConfirmation,
  toSave,
  type DraftProblem,
} from "./botModel";
import { draftProblemText } from "./botText";
import { useEditorEscape } from "./useEditorEscape";
import styles from "./Bots.module.css";

/** What the editor opens on. */
export interface BotEditing {
  /** The stored handle, or `null` for a bot that is not saved yet. */
  original: string | null;
  draft: Bot;
  /** Whether the copy's access was lowered from what its repository asked for. */
  accessLowered?: boolean;
  /** Show the draft's problems at once: it is a stored bot that cannot be used as it is. */
  showProblems?: boolean;
}

interface BotEditorProps {
  editing: BotEditing;
  /** Handles of all the owner's app bots. */
  appHandles: readonly string[];
  builtinHandles: readonly string[];
  /**
   * Called after every save. With `warnings` the editor stays open to show
   * them. The fields stay disabled until it resolves.
   */
  onSaved: (handle: string, warnings: readonly BotIssue[]) => Promise<void>;
  onClose: () => void;
}

export function BotEditor({ editing, appHandles, builtinHandles, onSaved, onClose }: BotEditorProps) {
  const { t } = useTranslation("settings");
  const id = useId();
  const registry = useModelRegistry();
  const catalog = useRecipeCatalog(null);
  const [draft, setDraft] = useState(editing.draft);
  // These move on after a save that left the editor open.
  const [unchanged, setUnchanged] = useState(editing.draft);
  const [original, setOriginal] = useState(editing.original);
  const [hadAccess, setHadAccess] = useState<BotPermission>(
    editing.original === null ? "review" : editing.draft.permission,
  );
  const [accessConfirmed, setAccessConfirmed] = useState(false);
  const [showProblems, setShowProblems] = useState(editing.showProblems ?? false);
  const [warnings, setWarnings] = useState<BotIssue[]>([]);
  const [saved, setSaved] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [takenHandle, setTakenHandle] = useState<string | null>(null);
  const [pickingIcon, setPickingIcon] = useState(false);
  const [askDiscard, setAskDiscard] = useState(false);
  const beforeAsk = useRef<Element | null>(null);
  /** The move to carry out on Discard, when it is not just closing the editor. */
  const heldMove = useRef<(() => void) | null>(null);
  /** Where focus was when a save began, and where to put it when the save ends. */
  const saveFocus = useRef<{ from: Element | null; to: Element | null } | null>(null);
  const keep = useRef<HTMLButtonElement>(null);
  const root = useRef<HTMLDivElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);

  useEffect(() => heading.current?.focus(), []);
  useEffect(() => {
    if (askDiscard) keep.current?.focus();
  }, [askDiscard]);
  useEffect(() => {
    if (saving || !saveFocus.current) return;
    const { from, to } = saveFocus.current;
    saveFocus.current = null;
    // A disabled field loses focus and cannot take it, so this waits for the fields to come back.
    const active = document.activeElement;
    if (active && active !== document.body && active !== from) return;
    if (to instanceof HTMLElement && to.isConnected) to.focus();
  }, [saving]);

  const isChanged = () => JSON.stringify(draft) !== JSON.stringify(unchanged);
  useUnsavedEditor(isChanged());
  const ask = (move: (() => void) | null) => {
    if (!askDiscard) beforeAsk.current = document.activeElement;
    heldMove.current = move;
    setAskDiscard(true);
    keep.current?.focus();
  };
  const focusBack = () => {
    const back = beforeAsk.current;
    if (!(back instanceof HTMLElement) || back === document.body || !back.isConnected) return false;
    back.focus();
    return true;
  };
  const keepEditing = () => {
    heldMove.current = null;
    setAskDiscard(false);
    if (!focusBack()) heading.current?.focus();
  };
  const discard = () => {
    const move = heldMove.current;
    if (!move) {
      onClose();
      return;
    }
    heldMove.current = null;
    move();
    // So that typing goes on in the search field that asked.
    focusBack();
  };

  useSettingsLeaveGuard((leave) => {
    if (!isChanged()) return false;
    ask(leave);
    return true;
  });

  useEditorEscape(root, () => {
    if (askDiscard) {
      keepEditing();
    } else if (pickingIcon) {
      setPickingIcon(false);
      root.current?.querySelector<HTMLElement>('[data-field="picture.choose"]')?.focus();
    } else if (saving && !saved) {
      // The save decides whether the editor closes.
    } else if (isChanged()) {
      ask(null);
    } else {
      onClose();
    }
  });

  const patch = (next: Partial<Bot>) => {
    setDraft((d) => ({ ...d, ...next }));
    setSaved(false);
    // The warnings are about the saved instructions and agents.
    if (next.instructions || next.agent || next.fallback) setWarnings([]);
  };

  const mustConfirm = needsConfirmation(draft.permission, hadAccess);
  const bot = toSave(draft);
  const problems = draftProblems(bot, {
    otherHandles: [
      ...appHandles.filter((h) => original === null || handleKey(h) !== handleKey(original)),
      ...(takenHandle ? [takenHandle] : []),
    ],
    builtins: catalog.builtins,
    accessConfirmed: !mustConfirm || accessConfirmed,
  });
  const messageFor = (field: DraftProblem["field"]): string | null => {
    if (!showProblems) return null;
    const texts = problems.filter((p) => p.field === field).map((p) => draftProblemText(p, t));
    return texts.length > 0 ? texts.join(" ") : null;
  };

  const focusProblem = (field: DraftProblem["field"]) => {
    const selector =
      field === "access"
        ? '[data-field="access.confirm"]'
        : field === "instructions"
          ? '[data-field="instructions"] :is(select, input, textarea)'
          : `[data-field="${field}"]`;
    root.current?.querySelector<HTMLElement>(selector)?.focus();
  };

  const save = async () => {
    setShowProblems(true);
    setError(null);
    setSaved(false);
    if (problems.length > 0) {
      focusProblem(problems[0].field);
      return;
    }
    saveFocus.current = { from: document.activeElement, to: document.activeElement };
    setSaving(true);
    try {
      const result = original === null ? await createBot(bot) : await updateBot(original, bot);
      setUnchanged(draft);
      heldMove.current = null;
      setAskDiscard(false);
      setOriginal(result.bot.handle);
      setHadAccess(result.bot.permission);
      setAccessConfirmed(false);
      setWarnings(result.warnings);
      setSaved(true);
      await onSaved(result.bot.handle, result.warnings);
    } catch (err) {
      if (factoryErrorCode(err) === "bot_handle_taken") {
        setTakenHandle(bot.handle);
        if (saveFocus.current) saveFocus.current.to = root.current?.querySelector('[data-field="handle"]') ?? null;
      } else {
        setError(factoryErrorMessage(err));
      }
    } finally {
      setSaving(false);
    }
  };

  const setFallback = (fallback: RecipeAgent[]) => patch({ fallback });
  const warningAt = (fallback: number | null) => {
    const name = commandWarning(warnings, fallback);
    return name === null ? null : t("bots_warning_command", { name });
  };
  const handleError = messageFor("handle");
  const instructionsError = messageFor("instructions");
  const timeoutError = messageFor("timeout");
  const replacesBuiltin = builtinHandles.some((h) => handleKey(h) === handleKey(bot.handle));
  const label = draft.name.trim() || draft.handle || t("bots_unnamed");

  return (
    <div ref={root}>
      <form
        className={styles.editor}
        data-testid="bot-editor"
        aria-labelledby={`${id}-title`}
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          if (!saving) void save();
        }}
      >
        <h2 id={`${id}-title`} ref={heading} tabIndex={-1} className={settings.sectionTitle}>
          {original === null ? t("bots_editor_new") : t("bots_editor_edit", { handle: original })}
        </h2>

        {/* What is typed during a save would be neither in it nor kept. */}
        <fieldset className={styles.fields} disabled={saving} data-field="fields">
          <div className={styles.field}>
            <label className={styles.label} htmlFor={`${id}-name`}>
              {t("bots_name")}
            </label>
            <input
              id={`${id}-name`}
              className={styles.input}
              data-field="name"
              value={draft.name}
              maxLength={80}
              onChange={(e) => patch({ name: e.target.value })}
            />
          </div>

          <div className={styles.field}>
            <label className={styles.label} htmlFor={`${id}-handle`}>
              {t("bots_handle")}
            </label>
            <input
              id={`${id}-handle`}
              className={styles.monoInput}
              data-field="handle"
              value={draft.handle}
              placeholder="security-reviewer"
              autoCapitalize="none"
              autoCorrect="off"
              spellCheck={false}
              aria-required="true"
              aria-invalid={handleError !== null}
              aria-describedby={handleError ? `${id}-handle-hint ${id}-handle-error` : `${id}-handle-hint`}
              onChange={(e) => patch({ handle: e.target.value })}
            />
            <p id={`${id}-handle-hint`} className={styles.hint}>
              {replacesBuiltin ? t("bots_handle_replaces_builtin") : t("bots_handle_hint")}
            </p>
            <FieldMessage id={`${id}-handle-error`} text={handleError} />
          </div>

          <BotPictureField
            picture={draft.picture}
            onChange={(picture) => patch({ picture })}
            picking={pickingIcon}
            onPickingChange={setPickingIcon}
          />

          <div className={styles.field}>
            <label className={styles.label} htmlFor={`${id}-purpose`}>
              {t("bots_purpose")}
            </label>
            <input
              id={`${id}-purpose`}
              className={styles.input}
              data-field="purpose"
              value={draft.purpose}
              aria-describedby={`${id}-purpose-hint`}
              onChange={(e) => patch({ purpose: e.target.value })}
            />
            <p id={`${id}-purpose-hint`} className={styles.hint}>
              {t("bots_purpose_hint")}
            </p>
          </div>

          <fieldset
            className={styles.fieldset}
            data-field="instructions"
            aria-describedby={instructionsError ? `${id}-instructions-error` : undefined}
          >
            <legend className={styles.label}>{t("bots_instructions")}</legend>
            <PromptSourceEditor
              prompt={draft.instructions}
              onChange={(instructions) => patch({ instructions })}
              builtins={catalog.builtins}
              skills={catalog.skills}
              field="instructions"
              defaultHint=""
              messages={[]}
              modes={INSTRUCTION_MODES}
              inlineHint={t("bots_instructions_hint")}
            />
            <FieldMessage id={`${id}-instructions-error`} text={instructionsError} />
            {catalog.error && <p className={styles.hint}>{t("bots_catalog_error", { message: catalog.error })}</p>}
          </fieldset>

          <fieldset className={styles.fieldset} data-field="agent">
            <legend className={styles.label}>{t("bots_agent")}</legend>
            <AgentRow
              agent={draft.agent}
              onChange={(agent) => patch({ agent })}
              registry={registry}
              label={t("bots_agent_of", { name: label })}
              field="agent"
            />
            <FieldMessage id={`${id}-agent-warning`} text={warningAt(null)} warning />
          </fieldset>

          <fieldset className={styles.fieldset} data-field="fallback" aria-describedby={`${id}-fallback-hint`}>
            <legend className={styles.label}>{t("bots_fallback")}</legend>
            <p id={`${id}-fallback-hint`} className={styles.hint}>
              {t("bots_fallback_hint")}
            </p>
            {draft.fallback.map((agent, i) => (
              <div key={i}>
                <AgentRow
                  agent={agent}
                  onChange={(next) => setFallback(draft.fallback.map((a, j) => (j === i ? next : a)))}
                  onRemove={() => {
                    setFallback(draft.fallback.filter((_, j) => j !== i));
                    // The button that had focus is going away.
                    root.current?.querySelector<HTMLElement>('[data-field="fallback.add"]')?.focus();
                  }}
                  registry={registry}
                  label={t("bots_fallback_n", { n: i + 1 })}
                  field={`fallback.${i}`}
                />
                <FieldMessage id={`${id}-fallback-${i}-warning`} text={warningAt(i)} warning />
              </div>
            ))}
            <Button
              size="sm"
              className={styles.start}
              data-field="fallback.add"
              onClick={() => setFallback([...draft.fallback, emptyAgent()])}
            >
              {t("bots_fallback_add")}
            </Button>
          </fieldset>

          <BotAccessField
            legend={t("bots_access")}
            hint={editing.accessLowered ? t("bots_access_lowered") : undefined}
            levels={PERMISSIONS}
            value={draft.permission}
            onChange={(permission) => {
              setAccessConfirmed(false);
              patch({ permission });
            }}
            mustConfirm={mustConfirm}
            confirmed={accessConfirmed}
            onConfirm={setAccessConfirmed}
            error={messageFor("access")}
          />

          <div className={styles.field}>
            <label className={styles.label} htmlFor={`${id}-format`}>
              {t("bots_answer")}
            </label>
            <select
              id={`${id}-format`}
              className={styles.select}
              data-field="answer_format"
              value={draft.answer_format}
              aria-describedby={`${id}-format-hint`}
              onChange={(e) => {
                const next = ANSWER_FORMATS.find((f) => f === e.target.value);
                if (next) patch({ answer_format: next });
              }}
            >
              {ANSWER_FORMATS.map((f) => (
                <option key={f} value={f}>
                  {t(`bots_answer_${f}`)}
                </option>
              ))}
            </select>
            <p id={`${id}-format-hint`} className={styles.hint}>
              {t(`bots_answer_${draft.answer_format}_desc`)}
            </p>
          </div>

          <div className={styles.field}>
            <label className={styles.label} htmlFor={`${id}-timeout`}>
              {t("bots_timeout")}
            </label>
            <input
              id={`${id}-timeout`}
              className={styles.numberInput}
              type="number"
              min={1}
              step={1}
              data-field="timeout"
              value={draft.timeout_minutes ?? ""}
              placeholder={String(DEFAULT_TIMEOUT_MINUTES)}
              aria-invalid={timeoutError !== null}
              aria-describedby={timeoutError ? `${id}-timeout-hint ${id}-timeout-error` : `${id}-timeout-hint`}
              onChange={(e) => patch({ timeout_minutes: parseTimeout(e.target.value) })}
            />
            <p id={`${id}-timeout-hint`} className={styles.hint}>
              {t("bots_timeout_hint", { minutes: DEFAULT_TIMEOUT_MINUTES })}
            </p>
            <FieldMessage id={`${id}-timeout-error`} text={timeoutError} />
          </div>
        </fieldset>

        {askDiscard && (
          <div className={styles.confirm} role="group" aria-labelledby={`${id}-discard`} data-field="discard">
            <p id={`${id}-discard`} role="alert" className={styles.confirmText}>
              {t("bots_discard_question")}
            </p>
            <div className={styles.foot}>
              <Button ref={keep} size="sm" data-field="discard.keep" onClick={keepEditing}>
                {t("bots_discard_keep")}
              </Button>
              <Button size="sm" variant="destructive" data-field="discard.confirm" onClick={discard}>
                {t("bots_discard_confirm")}
              </Button>
            </div>
          </div>
        )}

        <div className={styles.foot}>
          <Button type="submit" variant="primary" data-field="save" aria-disabled={saving}>
            {saving ? t("bots_saving") : t("bots_save")}
          </Button>
          <Button data-field="close" onClick={() => (isChanged() && !saving ? ask(null) : onClose())}>
            {saved ? t("bots_done") : t("bots_cancel")}
          </Button>
          <span role="status" className={styles.hint}>
            {saved && warnings.length > 0 ? t("bots_saved_with_warnings") : ""}
          </span>
          {error && (
            <span role="alert" className={styles.fieldError}>
              {t("bots_save_failed", { message: error })}
            </span>
          )}
        </div>
      </form>
    </div>
  );
}
