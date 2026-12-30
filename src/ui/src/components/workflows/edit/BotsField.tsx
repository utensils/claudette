import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import type { AgentsWorkflowStep } from "../../../types/workflowDefinitions";
import { revealHidden } from "../../../utils/revealInvisible";
import { handleKey, isValidHandle } from "../../settings/bots/botModel";
import { Button, Icon, SegmentedControl } from "../../ui";
import { accessMismatch, botFor, botTrouble, type BotView } from "../page/pageModel";
import { Field } from "./fields";
import styles from "./Editor.module.css";

const PREFIX = "lua:";

interface BotsFieldProps {
  step: AgentsWorkflowStep;
  bots: BotView | null;
  onUse: (use: string[] | undefined) => void;
  /** `typing` is set while a plugin's name is being typed. */
  onChoose: (choose: string | undefined, typing: boolean) => void;
}

/** Who does a bot step: bots from a list, or a plugin that picks them. */
export function BotsField({ step, bots, onUse, onChoose }: BotsFieldProps) {
  const { t } = useTranslation("workflows");
  const requestNewBot = useAppStore((s) => s.requestNewBot);
  const openSettings = useAppStore((s) => s.openSettings);
  const use = step.use ?? [];
  const writes = step.access === "write";
  const picked = step.choose !== undefined && step.choose !== null;
  const taken = new Set(use.map(handleKey));
  const offered = (bots?.bots ?? []).filter(
    (b) => !b.shadowed_by && b.access !== null && b.handle && !taken.has(handleKey(b.handle)),
  );
  const plugin = step.choose?.startsWith(PREFIX) ? step.choose.slice(PREFIX.length) : (step.choose ?? "");

  return (
    <div className={styles.field}>
      <span className={styles.label}>{t("panel.who")}</span>
      <SegmentedControl<"bots" | "plugin">
        size="sm"
        aria-label={t("panel.who")}
        value={picked ? "plugin" : "bots"}
        onChange={(mode) => (mode === "plugin" ? onChoose(PREFIX, false) : onChoose(undefined, false))}
        options={[
          { value: "bots", label: t("editor.these_bots") },
          { value: "plugin", label: t("editor.a_plugin") },
        ]}
      />
      {picked ? (
        <Field label={t("editor.plugin_name")} hint={t("editor.plugin_hint")}>
          {(id) => (
            <input
              id={id}
              className={styles.input}
              data-field="step.plugin"
              value={plugin}
              spellCheck={false}
              onChange={(e) => onChoose(`${PREFIX}${e.target.value}`, true)}
            />
          )}
        </Field>
      ) : (
        <>
          {use.length > 0 && (
            <ul className={styles.chips}>
              {use.map((handle) => {
                const bot = bots ? botFor(bots.bots, handle) : undefined;
                const shown = bot?.bot?.name ? revealHidden(bot.bot.name) : `@${revealHidden(handle)}`;
                return (
                  <li key={handle} className={styles.chip}>
                    <span>{shown}</span>
                    <Button
                      size="sm"
                      variant="ghost"
                      data-field="step.bot.remove"
                      aria-label={t("editor.remove_bot", { bot: shown })}
                      onClick={() => onUse(use.filter((h) => h !== handle))}
                    >
                      <Icon name="close" size={12} />
                    </Button>
                  </li>
                );
              })}
            </ul>
          )}
          {use.map((handle) => {
            const mismatch = accessMismatch(bots ? botFor(bots.bots, handle) : undefined, writes);
            if (!mismatch) return null;
            return (
              <p key={handle} className={styles.problem} data-testid="bot-access">
                <Icon name="warning" size={14} />
                <span>
                  <strong>@{revealHidden(handle)}</strong> {t(`bot.${mismatch}`)}
                </span>
              </p>
            );
          })}
          {use.map((handle) => {
            const trouble = bots ? botTrouble(bots, handle) : null;
            if (!trouble) return null;
            const name = revealHidden(handle);
            return (
              <div key={handle} className={styles.field}>
                <span className={styles.problem}>
                  <Icon name="warning" size={14} />
                  <span>{t(`bot.${trouble}`, { handle: name })}</span>
                </span>
                {trouble === "missing" ? (
                  isValidHandle(handle) && (
                    <Button size="sm" data-field="bot.create" onClick={() => requestNewBot(handle, writes)}>
                      {t("bot.create", { handle: name })}
                    </Button>
                  )
                ) : (
                  <Button size="sm" data-field="bot.manage" onClick={() => openSettings("bots")}>
                    {t("bot.open_settings")}
                  </Button>
                )}
              </div>
            );
          })}
          {writes && use.length > 0 ? (
            <p className={styles.hint}>{t("editor.one_bot")}</p>
          ) : (
            <select
              className={styles.input}
              data-field="step.bot.add"
              aria-label={t("editor.add_bot")}
              value=""
              onChange={(e) => e.target.value && onUse([...use, e.target.value])}
            >
              <option value="">{bots ? t("editor.add_bot") : t("editor.bots_unread")}</option>
              {offered.map((b) => (
                <option key={b.handle} value={b.handle}>
                  {b.bot?.name ? `${revealHidden(b.bot.name)} (@${revealHidden(b.handle)})` : `@${revealHidden(b.handle)}`}
                </option>
              ))}
            </select>
          )}
        </>
      )}
    </div>
  );
}
