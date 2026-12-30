import { useId } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import type { WorkflowDefinition } from "../../../types/workflowDefinitions";
import { isValidHandle } from "../../settings/bots/botModel";
import { Button, Icon, Surface } from "../../ui";
import { describeStep, nameOf, type WorkflowModel } from "../map";
import { revealHidden } from "../../../utils/revealInvisible";
import { botFor, botTrouble, swapBot, type BotView } from "./pageModel";
import { nextRows } from "./stepNext";
import styles from "./Workflows.module.css";

interface StepPanelProps {
  /** As it is shown. */
  definition: unknown;
  model: WorkflowModel;
  stepId: string;
  bots: BotView | null;
  /** As it is written; null when it cannot be read, so no bot can be swapped. */
  written: WorkflowDefinition | null;
  onSwapBot: (definition: WorkflowDefinition) => void;
}

/** The selected step in plain words: who does it, what they can touch, and
 *  where each result leads. */
export function StepPanel({ definition, model, stepId, bots, written, onSwapBot }: StepPanelProps) {
  const { t } = useTranslation("workflows");
  const { t: tMap } = useTranslation("workflowMap");
  const heading = useId();
  const step = model.steps.get(stepId);
  if (!step) return null;
  const text = describeStep(tMap, model, { key: `s:${stepId}`, step });
  const next = nextRows(t, tMap, definition, model, step);

  return (
    <Surface as="aside" className={styles.panel} aria-labelledby={heading} data-testid="step-panel">
      <div className={styles.panelHead}>
        <span className={styles.tile} aria-hidden="true">
          <Icon name={text.icon} size={14} />
        </span>
        <h2 id={heading} className={styles.panelTitle}>
          {text.title}
        </h2>
      </div>

      <section className={styles.panelSection}>
        <h3 className={styles.label}>{t("panel.who")}</h3>
        {step.kind === "agents" ? (
          step.chooser ? (
            <span>{t("panel.chosen", { name: nameOf(step.chooser) })}</span>
          ) : (
            <ul className={styles.bots}>
              {step.agents.map((handle) => (
                <BotLine
                  key={handle}
                  handle={handle}
                  bots={bots}
                  inStep={step.agents}
                  writes={step.writes}
                  written={written}
                  onSwapBot={onSwapBot}
                />
              ))}
            </ul>
          )
        ) : (
          <span>{t(`panel.who_${step.kind}`)}</span>
        )}
      </section>

      {step.kind !== "end" && (
        <section className={styles.panelSection}>
          <h3 className={styles.label}>{t("panel.touches")}</h3>
          {step.kind === "agents" && <span>{step.writes ? t("panel.writes") : t("panel.reads")}</span>}
          {step.kind === "gate" && <span>{t("panel.gate_touches")}</span>}
          {step.kind === "command" && (
            <>
              <code className={styles.command}>{step.run.join(" ")}</code>
              <span>{t("panel.command_touches")}</span>
            </>
          )}
          {step.kind === "scm" && (
            <span>
              {step.action === "create_pull_request"
                ? t("panel.scm_pull_request")
                : t("panel.scm_other", { action: nameOf(step.action ?? "") })}
            </span>
          )}
          {(step.kind === "command" || step.kind === "scm") && (
            <span>{step.needsApproval ? t("panel.after_approval") : t("panel.without_approval")}</span>
          )}
        </section>
      )}

      <section className={styles.panelSection}>
        <h3 className={styles.label}>{t("panel.next")}</h3>
        {step.kind === "end" ? (
          <span>{text.finishes ? t("panel.ends_done") : t("panel.ends_stopped")}</span>
        ) : (
          <dl className={styles.next}>
            {next.map((row) => (
              <div key={row.key} className={styles.nextRow}>
                <dt>{row.result}</dt>
                <dd>{row.then}</dd>
              </div>
            ))}
          </dl>
        )}
      </section>
    </Surface>
  );
}

/** A bot the step names, with what it can do here or why it cannot be used. */
function BotLine({
  handle,
  bots,
  inStep,
  writes,
  written,
  onSwapBot,
}: {
  handle: string;
  bots: BotView | null;
  inStep: string[];
  writes: boolean;
  written: WorkflowDefinition | null;
  onSwapBot: (definition: WorkflowDefinition) => void;
}) {
  const { t } = useTranslation("workflows");
  const requestNewBot = useAppStore((s) => s.requestNewBot);
  const openSettings = useAppStore((s) => s.openSettings);
  const bot = bots ? botFor(bots.bots, handle) : undefined;
  const trouble = bots ? botTrouble(bots, handle) : null;
  const taken = new Set(inStep.map((h) => h.toLowerCase()));
  // What the step asks for and what the bot can do are set apart.
  const mismatch =
    bot?.access == null ? null : (bot.access === "standard" || bot.access === "full") === writes ? null : writes;
  const others = (bots?.bots ?? []).filter(
    (b) => !b.shadowed_by && b.access !== null && !taken.has(b.handle.toLowerCase()),
  );

  return (
    <li className={styles.bot}>
      <span>
        <strong>{bot?.bot?.name ? revealHidden(bot.bot.name) : nameOf(handle)}</strong>{" "}
        <span className={styles.path}>@{revealHidden(handle)}</span>
      </span>
      {bot?.access && <span className={styles.hint}>{t(`access.${bot.access}`)}</span>}
      {bot?.source === "repository" && <span className={styles.hint}>{t("bot.needs_trust")}</span>}
      {!bot && bots?.partial && <span className={styles.hint}>{t("bot.unknown")}</span>}
      {mismatch !== null && (
        <span className={styles.warning}>
          <Icon name="warning" size={14} />
          <span>{t(mismatch ? "bot.cannot_edit" : "bot.can_edit")}</span>
        </span>
      )}
      {trouble && (
        <>
          <span className={styles.warning}>
            <Icon name="warning" size={14} />
            <span>{t(`bot.${trouble}`, { handle: revealHidden(handle) })}</span>
          </span>
          <span className={styles.botActions}>
            {trouble === "missing" && isValidHandle(handle) && (
              <Button size="sm" data-field="bot.create" onClick={() => requestNewBot(handle, writes)}>
                {t("bot.create", { handle: revealHidden(handle) })}
              </Button>
            )}
            {trouble !== "missing" && (
              <Button size="sm" data-field="bot.manage" onClick={() => openSettings("bots")}>
                {t("bot.open_settings")}
              </Button>
            )}
            {written && others.length > 0 && (
              <select
                className={styles.select}
                data-field="bot.pick"
                aria-label={t("bot.pick_label", { handle: revealHidden(handle) })}
                value=""
                onChange={(e) => onSwapBot(swapBot(written, handle, e.target.value))}
              >
                <option value="">{t("bot.pick")}</option>
                {others.map((b) => (
                  <option key={b.handle} value={b.handle}>
                    @{revealHidden(b.handle)}
                  </option>
                ))}
              </select>
            )}
          </span>
        </>
      )}
    </li>
  );
}
