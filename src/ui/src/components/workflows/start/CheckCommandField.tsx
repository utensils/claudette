import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { WorkflowCheckCommand } from "../../../types/workflowRuns";
import { revealHidden } from "../../../utils/revealInvisible";
import { CommandField } from "../edit/CommandField";
import { commandText } from "./startModel";
import styles from "./Start.module.css";

const same = (a: readonly string[], b: readonly string[]) => JSON.stringify(a) === JSON.stringify(b);

/** The command of one step for this run: the workflow's, the owner's last one,
 *  or a new one. */
export function CheckCommandField({
  command,
  chosen,
  onChange,
}: {
  command: WorkflowCheckCommand;
  /** Undefined for the workflow's own. */
  chosen: string[] | undefined;
  onChange: (run: string[] | undefined) => void;
}) {
  const { t } = useTranslation("workflows");
  const remembered =
    command.remembered && !same(command.remembered, command.run) ? command.remembered : null;
  // Once picked, typing through the remembered command must not take the
  // field away.
  const [writing, setWriting] = useState(false);
  const value =
    chosen === undefined
      ? "workflow"
      : !writing && remembered && same(chosen, remembered)
        ? "last"
        : "other";
  const label = t("start.check_command", {
    step: revealHidden(command.title ?? command.step),
  });
  return (
    <div className={styles.field}>
      <label className={styles.field}>
        <span className={styles.label}>{label}</span>
        <select
          className={styles.input}
          data-field="start.command"
          value={value}
          onChange={(e) => {
            setWriting(e.target.value === "other");
            if (e.target.value === "workflow") onChange(undefined);
            else if (e.target.value === "last") onChange(remembered ?? undefined);
            else onChange([...command.run]);
          }}
        >
          <option value="workflow">{commandText(command.run)}</option>
          {remembered && (
            <option value="last">
              {t("start.command_last", { command: commandText(remembered) })}
            </option>
          )}
          <option value="other">{t("start.command_other")}</option>
        </select>
      </label>
      {value === "other" && chosen && <CommandField run={chosen} onChange={(run) => onChange(run)} />}
      {/* A field shows invisible and direction-changing characters as nothing. */}
      {value === "other" && chosen?.some((part) => revealHidden(part) !== part) && (
        <pre className={styles.command}>{commandText(chosen)}</pre>
      )}
    </div>
  );
}
