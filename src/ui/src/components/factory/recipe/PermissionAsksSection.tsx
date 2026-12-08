import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import type { PermissionAsks, Recipe } from "../../../types/factory";
import { SegmentedControl } from "../../ui";
import {
  commandsText,
  parseCommands,
  permissionAsksOf,
  withLeadCommands,
  withPermissionAsks,
} from "./permissionAsks";
import styles from "./RecipeEditor.module.css";

interface PermissionAsksSectionProps {
  recipe: Recipe;
  onChange: (next: Recipe) => void;
  /** Problems the backend found with the lead's commands (kept even when hidden). */
  overCeilingCount?: number;
}

/**
 * The recipe's "Permission asks" control: the owner (default) or the lead
 * decides a member's questions and a reviewer's refused commands. The list of
 * commands the lead may allow is shown only when the lead decides. Controlled;
 * nothing is saved here.
 */
export function PermissionAsksSection({ recipe, onChange, overCeilingCount = 0 }: PermissionAsksSectionProps) {
  const { t } = useTranslation("factoryRecipe");
  const id = useId();
  const value = permissionAsksOf(recipe);
  // The textarea keeps what was typed (a trailing newline, a half-written
  // line); the recipe holds the parsed list. Typed text is dropped when the
  // recipe's list changes from elsewhere (a template, "Reset").
  const [typed, setTyped] = useState<{ text: string; commands: string[] } | null>(null);
  const current = recipe.lead_allowable_commands ?? [];
  const sameAsRecipe = typed && JSON.stringify(typed.commands) === JSON.stringify(current);
  const text = sameAsRecipe ? typed.text : commandsText(recipe);

  return (
    <div data-field="permission-asks">
      <span className={styles.fieldLabel} id={`${id}-label`}>
        {t("asks.title")}
      </span>
      <SegmentedControl<PermissionAsks>
        size="sm"
        aria-labelledby={`${id}-label`}
        value={value}
        options={[
          { value: "owner", label: t("asks.owner") },
          { value: "lead", label: t("asks.lead") },
        ]}
        onChange={(next) => onChange(withPermissionAsks(recipe, next))}
      />
      <p className={styles.hint}>{t("asks.help")}</p>
      {value === "owner" && overCeilingCount > 0 && (
        <p className={styles.hint} data-field="lead-commands-kept">
          {t("asks.kept_hint")}
        </p>
      )}
      {value === "lead" && (
        <div>
          <label className={styles.fieldLabel} htmlFor={`${id}-commands`}>
            {t("asks.commands_label")}
          </label>
          <textarea
            id={`${id}-commands`}
            className={styles.textarea}
            data-field="lead-allowable-commands"
            rows={3}
            spellCheck={false}
            placeholder={t("asks.commands_placeholder")}
            value={text}
            onChange={(e) => {
              const commands = parseCommands(e.target.value);
              setTyped({ text: e.target.value, commands });
              onChange(withLeadCommands(recipe, commands));
            }}
          />
          <p className={styles.hint}>{t("asks.commands_help")}</p>
        </div>
      )}
    </div>
  );
}
