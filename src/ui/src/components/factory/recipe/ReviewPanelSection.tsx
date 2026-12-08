import { useId, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import type { RecipeAgent, RecipeRole } from "../../../types/factory";
import type { Model } from "../../chat/modelRegistry";
import { AgentRow } from "./AgentRow";
import { PromptSourceEditor } from "./PromptSourceEditor";
import {
  addReviewerPerHarness,
  agentDisplay,
  emptyAgent,
  emptyPrompt,
  modelOptions,
  reviewPanelState,
  withReviewerPrompt,
} from "./recipeModel";
import styles from "./RecipeEditor.module.css";
import loopStyles from "./ReviewLoop.module.css";

interface ReviewPanelSectionProps {
  role: RecipeRole;
  onChange: (next: RecipeRole) => void;
  registry: readonly Model[];
  /** Localized problems with the role's agents. */
  issues: readonly string[];
  /** What reviewer `n` (from 0) is called, for screen readers. */
  agentLabel: (n: number) => string;
  /** Built-in brief names and skill / command names the reviewers' own prompts may pick. */
  builtins: readonly string[];
  skills: readonly string[];
  /** Localized problems with reviewer `n`'s own prompt, by position. */
  reviewerMessages?: Readonly<Record<number, readonly string[]>>;
}

/**
 * The agents of a review role: the panel of reviewers. Besides adding one
 * agent at a time, "Add a reviewer for each agent harness" fills the panel
 * with one reviewer per harness the model registry offers (Claude Code,
 * Codex, Antigravity, ...) and makes sure the merge step exists. Each row
 * says which harness it runs on, and a line under the list says how many
 * reviewers on how many harnesses there are and who consolidates them. Two
 * reviewers on the same backend and model get a hint, not an error.
 */
export function ReviewPanelSection({
  role,
  onChange,
  registry,
  issues,
  agentLabel,
  builtins,
  skills,
  reviewerMessages = {},
}: ReviewPanelSectionProps) {
  const { t } = useTranslation("factoryRecipe");
  // The two counted nouns live in `factory`, the namespace that carries plural forms.
  const { t: tCount } = useTranslation("factory");
  const id = useId();
  const defaultBackendId = useAppStore((s) => s.defaultAgentBackendId);
  const f = role.id;

  const harnessName = (harness: string | null) =>
    harness === null ? t("harness.unknown") : t(`harness.${harness}`, { defaultValue: harness });
  const plan = useMemo(
    () => addReviewerPerHarness(role, registry, defaultBackendId),
    [role, registry, defaultBackendId],
  );
  const state = useMemo(
    () => reviewPanelState(role, registry, defaultBackendId),
    [role, registry, defaultBackendId],
  );
  const options = useMemo(() => modelOptions(registry, t("agent.default_model")), [registry, t]);
  const setAgents = (agents: RecipeAgent[]) => onChange({ ...role, agents });

  const blockedReason =
    plan.blocked === "one_harness"
      ? t("panel.blocked_one_harness", { harness: harnessName(plan.harnesses[0] ?? null) })
      : plan.blocked === "all_covered"
        ? t("panel.blocked_all_covered")
        : null;
  const counts = {
    reviewers: tCount("panel.reviewers", { count: state.reviewers }),
    harnesses: tCount("panel.harnesses", { count: state.harnesses }),
  };
  const stateLine =
    state.reviewers < 2
      ? t("panel.state_single", counts)
      : role.merge
        ? t("panel.state", { ...counts, merge: agentDisplay(role.merge.agent, options, t("agent.app_default")) })
        : t("panel.state_no_merge", counts);

  return (
    <div className={styles.block}>
      <h4 className={styles.blockTitle}>{t("role.agents")}</h4>
      <p className={styles.hint}>{t("role.agents_hint_review")}</p>
      {role.agents.map((agent, i) => (
        <div key={i} className={loopStyles.reviewer} data-reviewer={i}>
          <AgentRow
            agent={agent}
            label={agentLabel(i)}
            field={`${f}.agents.${i}`}
            registry={registry}
            harness={t("agent.harness", { harness: harnessName(state.harnessOf[i] ?? null) })}
            onChange={(next) => setAgents(role.agents.map((a, j) => (j === i ? next : a)))}
            onRemove={() => setAgents(role.agents.filter((_, j) => j !== i))}
          />
          <PromptSourceEditor
            prompt={agent.prompt ?? emptyPrompt()}
            onChange={(prompt) =>
              setAgents(role.agents.map((a, j) => (j === i ? withReviewerPrompt(a, prompt) : a)))
            }
            builtins={builtins}
            skills={skills}
            field={`${f}.agents.${i}.prompt`}
            defaultLabel={t("reviewer.same_as_role")}
            defaultHint={t("reviewer.same_as_role_hint")}
            showAppend={false}
            messages={reviewerMessages[i] ?? []}
          />
        </div>
      ))}
      <div className={styles.panelActions}>
        <button
          type="button"
          className={styles.btn}
          data-field={`${f}.agents.add`}
          onClick={() => setAgents([...role.agents, emptyAgent()])}
        >
          {t("role.add_agent")}
        </button>
        <button
          type="button"
          className={styles.btn}
          data-field={`${f}.agents.add_each`}
          disabled={plan.blocked !== null}
          aria-describedby={`${id}-each`}
          onClick={() => onChange(plan.role)}
        >
          {t("panel.add_each")}
        </button>
      </div>
      <p className={styles.hint} id={`${id}-each`} data-field={`${f}.agents.add_each_hint`}>
        {blockedReason ?? t("panel.add_each_hint")}
      </p>
      {state.reviewers > 0 && (
        <p className={styles.panelState} role="status" data-field={`${f}.agents.state`}>
          {stateLine}
        </p>
      )}
      {state.sameRead.map((group) => (
        <p key={group.join("-")} className={styles.hint} data-field={`${f}.agents.same_read`}>
          {t("panel.same_read", { reviewers: group.join(", ") })}
        </p>
      ))}
      {issues.map((m) => (
        <p key={m} className={styles.issue} role="alert">
          {m}
        </p>
      ))}
    </div>
  );
}
