import { useTranslation } from "react-i18next";
import type { Bot } from "../../../types/bots";
import type {
  BotImportPreview,
  ConflictResolution,
  NameHolder,
  Renames,
  SavedAs,
  WorkflowImportPreview,
} from "../../../types/bundle";
import type { WorkflowDefinition } from "../../../types/workflowDefinitions";
import { revealHidden } from "../../../utils/revealInvisible";
import styles from "./BundleModals.module.css";

/** Whether overwriting would stop a built-in or repository item from being used. */
export function hidesOthers(holders: readonly NameHolder[]): boolean {
  return holders.some((h) => h.source === "builtin" || h.source === "repository");
}

/** What has the imported item's name already. */
export function ConflictBadges({ holders }: { holders: readonly NameHolder[] }) {
  const { t } = useTranslation("settings");
  const label = (h: NameHolder) => {
    if (h.source === "app") return t("bundle_conflict_badge");
    if (h.source === "bundle") return t("bundle_conflict_badge_bundle");
    if (h.source === "builtin") return t("bundle_conflict_badge_builtin");
    return t("bundle_conflict_badge_repository", { repository: revealHidden(h.repository) });
  };
  return holders.map((h, i) => (
    <span key={i} className={`${styles.badge} ${styles.badgeWarn}`} data-field="conflict">
      {label(h)}
    </span>
  ));
}

function savedAs(renames: Renames, policy: ConflictResolution): SavedAs | null {
  return policy === "skip" ? null : renames[policy];
}

/** The bot as it would be saved. */
export function savedBot(item: BotImportPreview, policy: ConflictResolution): Bot {
  const saved = savedAs(item.saved_as, policy);
  if (!saved) return item.bot;
  return { ...item.bot, handle: saved.id, name: saved.title ?? item.bot.name };
}

/** The workflow as it would be saved. */
export function savedDefinition(
  item: WorkflowImportPreview,
  policy: ConflictResolution,
): WorkflowDefinition {
  const saved = savedAs(item.saved_as, policy);
  if (!saved) return item.definition;
  return { ...item.definition, id: saved.id, ...(saved.title !== null && { title: saved.title }) };
}

/** Says what an item that gets a new id was called in the bundle. */
export function RenamedFrom({
  name,
  renames,
  policy,
}: {
  name: string;
  renames: Renames;
  policy: ConflictResolution;
}) {
  const { t } = useTranslation("settings");
  if (!savedAs(renames, policy)) return null;
  return (
    <p className={styles.hint} data-field="renamed-from">
      {t("bundle_renamed_from", { name: revealHidden(name) })}
    </p>
  );
}

/** Says that the bundle's workflows will not use a bot that gets a new name. */
export function RenamedBotNote({
  bot,
  policy,
}: {
  bot: BotImportPreview;
  policy: ConflictResolution;
}) {
  const { t } = useTranslation("settings");
  const renamed =
    policy === "rename"
      ? bot.conflict
      : policy === "overwrite" && bot.conflict_with.some((h) => h.source === "bundle");
  if (!renamed || bot.used_by.length === 0) return null;
  return (
    <p className={styles.hint} data-field="bot.renamed">
      {t("bundle_bot_renamed", {
        handle: revealHidden(bot.handle),
        workflows: revealHidden(bot.used_by.join(", ")),
      })}
    </p>
  );
}

/** What a bot is told, and what it may do. */
export function BotContents({ bot }: { bot: Bot }) {
  const { t } = useTranslation("settings");
  const { skill, command, builtin, inline, append } = bot.instructions;
  const parts: [string, string | null][] = [
    [t("bots_instructions"), inline],
    [t("bots_part_skill"), skill],
    [t("bots_part_command"), command],
    [t("bots_part_builtin"), builtin],
    [t("bots_part_append"), append],
  ];
  return (
    <>
      <p className={styles.hint} data-field="bot.access">
        {t(`bots_access_${bot.permission}_desc`)}
      </p>
      {parts.map(
        ([label, text]) =>
          text && (
            <div key={label}>
              <p className={styles.hint}>{label}</p>
              <pre className={styles.codePre} data-field="bot.instructions">
                {revealHidden(text)}
              </pre>
            </div>
          ),
      )}
    </>
  );
}

/**
 * The commands a workflow would run, and whether each waits for approval.
 * Arguments are quoted: where one ends, and a line break in it, can be seen.
 */
export function WorkflowCommands({ definition }: { definition: WorkflowDefinition }) {
  const { t } = useTranslation("settings");
  const commands = Object.entries(definition.steps).flatMap(([name, step]) =>
    step.type === "command" ? [{ name, step }] : [],
  );
  if (commands.length === 0) return null;
  return (
    <div>
      <p className={styles.hint}>{t("bundle_commands")}</p>
      <ul className={styles.commandList}>
        {commands.map(({ name, step }) => (
          <li key={name} className={styles.commandItem}>
            <span className={styles.mono}>{revealHidden(name)}</span>
            <code className={styles.commandCode} data-field="workflow.command">
              {revealHidden(step.run.map((arg) => JSON.stringify(arg)).join(" "))}
            </code>
            {step.needs_approval === false ? (
              <span className={`${styles.badge} ${styles.badgeWarn}`} data-field="command.approval">
                {t("bundle_command_no_approval")}
              </span>
            ) : (
              <span className={styles.badge} data-field="command.approval">
                {t("bots_approval_needed")}
              </span>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}

/** What is wrong with an item, or with an import. */
export function Problems({ messages }: { messages: readonly string[] }) {
  return messages.map((message, i) => (
    <p key={i} className={styles.error}>
      {revealHidden(message)}
    </p>
  ));
}

/** The item as it would be imported, so nothing in it goes unseen. */
export function FullContents({ value }: { value: unknown }) {
  const { t } = useTranslation("settings");
  return (
    <details>
      <summary className={styles.hint}>{t("bundle_full_contents")}</summary>
      <pre className={styles.codePre}>{revealHidden(JSON.stringify(value, null, 2))}</pre>
    </details>
  );
}
