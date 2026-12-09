import { useId } from "react";
import { useTranslation } from "react-i18next";
import {
  FINDING_PRIORITIES,
  FIX_MODES,
  LOOP_SCOPES,
  LOOP_THENS,
  MAX_AUTO_ROUNDS,
  REREVIEWS,
  STOP_RULES,
  type ReviewLoop,
  type StopRule,
} from "../../../types/factory";
import { Button, Icon, SegmentedControl } from "../../ui";
import styles from "./ReviewLoop.module.css";

interface ReviewLoopEditorProps {
  value: ReviewLoop;
  onChange: (next: ReviewLoop) => void;
  /** Show the loop but refuse edits (the loop is switched off, or the recipe is read-only). */
  disabled?: boolean;
  /** `data-field` prefix, e.g. `review.loop`. */
  field: string;
}

type BlockingChoice = "p0p1" | "any" | "custom";

const sameSet = (a: readonly string[], b: readonly string[]) =>
  a.length === b.length && a.every((x) => b.includes(x));

function blockingChoice(blocking: readonly string[]): BlockingChoice {
  if (sameSet(blocking, ["P0", "P1"])) return "p0p1";
  if (sameSet(blocking, FINDING_PRIORITIES)) return "any";
  return "custom";
}

/**
 * The review loop's policy as plain controls: who fixes, how many rounds run
 * without asking, what happens after, what makes a round needed, what later
 * rounds review, the growth stops, and which tasks it applies to. Controlled
 * and free of recipe or IPC knowledge, so a per-task override can mount it
 * the same way. Every edit spreads the value it was given, so a value a newer
 * app wrote (an unknown enum string, an unknown stop rule) survives.
 */
export function ReviewLoopEditor({ value, onChange, disabled = false, field }: ReviewLoopEditorProps) {
  const { t } = useTranslation("factoryLoop");
  const id = useId();
  const edit = (patch: Partial<ReviewLoop>) => onChange({ ...value, ...patch });

  const choice = blockingChoice(value.blocking);
  const toggleStop = (rule: StopRule, on: boolean) =>
    edit({
      stop_early: on
        ? [...value.stop_early.filter((r) => r !== rule), rule]
        : value.stop_early.filter((r) => r !== rule),
    });
  const unknown = (known: readonly string[], v: string) => (known.includes(v) ? null : v);
  const unknownValues = [
    unknown(FIX_MODES, value.fix),
    unknown(LOOP_THENS, value.then),
    unknown(REREVIEWS, value.rereview),
    unknown(LOOP_SCOPES, value.applies_to),
  ].filter((v): v is string => v !== null);

  return (
    <fieldset className={styles.editor} disabled={disabled} data-field={field}>
      <legend className={styles.title}>{t("loop.title")}</legend>

      <div className={styles.field} data-field={`${field}.fix`}>
        <span className={styles.label} id={`${id}-fix`}>
          {t("fix.label")}
        </span>
        <SegmentedControl
          aria-labelledby={`${id}-fix`}
          value={value.fix}
          onChange={(fix) => edit({ fix })}
          options={FIX_MODES.map((m) => ({ value: m, label: t(`fix.${m}`) }))}
        />
        <span className={styles.note}>{t("fix.hint")}</span>
      </div>

      <div className={styles.field}>
        <span className={styles.label} id={`${id}-rounds`}>
          {t("rounds.label")}
        </span>
        <div className={styles.stepper} role="group" aria-labelledby={`${id}-rounds`}>
          <Button
            size="sm"
            variant="secondary"
            data-field={`${field}.rounds.dec`}
            aria-label={t("rounds.fewer")}
            disabled={value.auto_rounds <= 1}
            onClick={() => edit({ auto_rounds: Math.max(1, value.auto_rounds - 1) })}
            icon={<Icon name="remove" size={14} />}
          />
          <span className={styles.stepValue} data-field={`${field}.rounds`} aria-live="polite">
            {value.auto_rounds}
          </span>
          <Button
            size="sm"
            variant="secondary"
            data-field={`${field}.rounds.inc`}
            aria-label={t("rounds.more")}
            disabled={value.auto_rounds >= MAX_AUTO_ROUNDS}
            onClick={() => edit({ auto_rounds: Math.min(MAX_AUTO_ROUNDS, value.auto_rounds + 1) })}
            icon={<Icon name="add" size={14} />}
          />
        </div>
      </div>

      <div className={styles.field} data-field={`${field}.then`}>
        <span className={styles.label} id={`${id}-then`}>
          {t("then.label")}
        </span>
        <SegmentedControl
          aria-labelledby={`${id}-then`}
          value={value.then}
          onChange={(then) => edit({ then })}
          options={LOOP_THENS.map((m) => ({ value: m, label: t(`then.${m}`) }))}
        />
      </div>

      <div className={styles.field} data-field={`${field}.blocking`}>
        <span className={styles.label} id={`${id}-blocking`}>
          {t("blocking.label")}
        </span>
        <SegmentedControl<BlockingChoice>
          aria-labelledby={`${id}-blocking`}
          value={choice}
          onChange={(next) => {
            if (next === "p0p1") edit({ blocking: ["P0", "P1"] });
            else if (next === "any") edit({ blocking: [...FINDING_PRIORITIES] });
          }}
          options={[
            { value: "p0p1", label: t("blocking.p0p1") },
            { value: "any", label: t("blocking.any") },
            ...(choice === "custom"
              ? [{ value: "custom" as const, label: value.blocking.join(", ") || t("blocking.none"), disabled: true }]
              : []),
          ]}
        />
      </div>

      <div className={styles.field} data-field={`${field}.rereview`}>
        <span className={styles.label} id={`${id}-rereview`}>
          {t("rereview.label")}
        </span>
        <SegmentedControl
          aria-labelledby={`${id}-rereview`}
          value={value.rereview}
          onChange={(rereview) => edit({ rereview })}
          options={REREVIEWS.map((m) => ({ value: m, label: t(`rereview.${m}`) }))}
        />
      </div>

      <div className={styles.field}>
        <span className={styles.label} id={`${id}-stop`}>
          {t("stop.label")}
        </span>
        <div className={styles.checks} role="group" aria-labelledby={`${id}-stop`}>
          {STOP_RULES.map((rule) => (
            <label key={rule} className={styles.check}>
              <input
                type="checkbox"
                data-field={`${field}.stop.${rule}`}
                checked={value.stop_early.includes(rule)}
                onChange={(e) => toggleStop(rule, e.target.checked)}
              />
              {t(`stop.${rule}`)}
            </label>
          ))}
        </div>
      </div>

      <div className={styles.field} data-field={`${field}.applies_to`}>
        <span className={styles.label} id={`${id}-scope`}>
          {t("scope.label")}
        </span>
        <SegmentedControl
          aria-labelledby={`${id}-scope`}
          value={value.applies_to}
          onChange={(applies_to) => edit({ applies_to })}
          options={LOOP_SCOPES.map((m) => ({ value: m, label: t(`scope.${m}`) }))}
        />
        <span className={styles.note}>{t("scope.hint")}</span>
      </div>

      {unknownValues.length > 0 && (
        <p className={styles.note} data-field={`${field}.unknown`}>
          {t("unknown_value", { values: unknownValues.join(", ") })}
        </p>
      )}
    </fieldset>
  );
}
