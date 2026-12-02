import { useId, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { X } from "lucide-react";
import type { RecipeAgent } from "../../../types/factory";
import type { Model } from "../../chat/modelRegistry";
import {
  agentKey,
  agentModel,
  applyModelOption,
  effortLevels,
  modelOptions,
} from "./recipeModel";
import styles from "./RecipeEditor.module.css";

interface AgentRowProps {
  agent: RecipeAgent;
  onChange: (next: RecipeAgent) => void;
  onRemove?: () => void;
  /** The composer's model registry (`useModelRegistry`). */
  registry: readonly Model[];
  /** What the row is, for screen readers and the remove button ("Reviewer 2"). */
  label: string;
  /** `data-field` prefix, e.g. `review.agents.1`. */
  field: string;
  /**
   * A line saying which harness the agent runs on ("Runs on Codex"). The
   * select's group heading is not visible once a model is chosen, so a
   * review panel passes this to show at a glance that its reviewers differ.
   */
  harness?: string;
}

/**
 * One agent: backend and model from the live model registry (the list the
 * composer's model picker shows, "app default" first), then effort from the
 * levels that model offers. An agent already in the recipe that the registry
 * no longer lists stays selectable, marked unavailable, rather than being
 * dropped.
 */
export function AgentRow({ agent, onChange, onRemove, registry, label, field, harness }: AgentRowProps) {
  const { t } = useTranslation("factoryRecipe");
  const id = useId();
  const options = useMemo(() => modelOptions(registry, t("agent.default_model")), [registry, t]);
  const groups = useMemo(() => {
    const byGroup = new Map<string, typeof options>();
    for (const o of options) byGroup.set(o.group, [...(byGroup.get(o.group) ?? []), o]);
    return [...byGroup.entries()];
  }, [options]);
  const key = agentKey(agent);
  const known = key === "" || options.some((o) => o.key === key);
  const levels = effortLevels(agent, registry);
  const entry = agentModel(agent, registry);

  return (
    <div className={styles.agentRow} role="group" aria-label={label}>
      <div className={styles.agentField}>
        <label className={styles.fieldLabel} htmlFor={`${id}-model`}>
          {t("agent.model")}
        </label>
        <select
          id={`${id}-model`}
          className={styles.select}
          data-field={`${field}.model`}
          value={key}
          onChange={(e) => onChange(applyModelOption(agent, e.target.value, options))}
        >
          <option value="">{t("agent.app_default")}</option>
          {groups.map(([group, items]) => (
            <optgroup key={group} label={group}>
              {items.map((o) => (
                <option key={o.key} value={o.key}>
                  {o.label}
                </option>
              ))}
            </optgroup>
          ))}
          {!known && (
            <option value={key}>
              {t("agent.unavailable", { name: [agent.backend_id, agent.model].filter(Boolean).join(" / ") })}
            </option>
          )}
        </select>
        {harness && (
          <p className={styles.hint} data-field={`${field}.harness`}>
            {harness}
          </p>
        )}
      </div>
      <div className={styles.agentField}>
        <label className={styles.fieldLabel} htmlFor={`${id}-effort`}>
          {t("agent.effort")}
        </label>
        <select
          id={`${id}-effort`}
          className={styles.select}
          data-field={`${field}.effort`}
          value={agent.effort ?? ""}
          disabled={!entry}
          onChange={(e) => onChange({ ...agent, effort: e.target.value || null })}
        >
          <option value="">{t("agent.effort_default")}</option>
          {levels.map((l) => (
            <option key={l.id} value={l.id}>
              {l.label}
            </option>
          ))}
          {agent.effort && !levels.some((l) => l.id === agent.effort) && (
            <option value={agent.effort}>{agent.effort}</option>
          )}
        </select>
      </div>
      {onRemove && (
        <button
          type="button"
          className={styles.iconBtn}
          data-field={`${field}.remove`}
          onClick={onRemove}
          aria-label={t("agent.remove", { label })}
          title={t("agent.remove", { label })}
        >
          <X size={14} aria-hidden="true" />
        </button>
      )}
    </div>
  );
}
