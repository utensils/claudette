import { useId, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Icon } from "../../ui";
import type { RecipeAgent, RecipeRole } from "../../../types/factory";
import type { PromptPreview } from "../../../types/factoryRecipe";
import type { Model } from "../../chat/modelRegistry";
import { AgentRow } from "./AgentRow";
import { PromptSourceEditor } from "./PromptSourceEditor";
import { ReviewPanelSection } from "./ReviewPanelSection";
import {
  LEAD_PERMISSION,
  ROLE_PERMISSIONS,
  defaultPermission,
  emptyAgent,
  isReviewKind,
  leadPermissionOk,
  newMerge,
  parseTimeout,
  type IssueField,
} from "./recipeModel";
import styles from "./RecipeEditor.module.css";

/** The outcome of a "Preview prompt" request, for the role it was made for. */
export type PreviewState =
  | { kind: "loading" }
  | { kind: "ready"; preview: PromptPreview }
  | { kind: "error"; message: string };

interface RoleEditorProps {
  role: RecipeRole;
  onChange: (next: RecipeRole) => void;
  onRemove?: () => void;
  registry: readonly Model[];
  builtins: readonly string[];
  skills: readonly string[];
  /** Localized problems of this role, by the field they concern. */
  messages: Record<IssueField, string[]>;
  onPreview: (merge: boolean) => void;
  previews: { prompt?: PreviewState; merge?: PreviewState };
  /** The review loop's section, shown inside the first review role. */
  reviewExtra?: ReactNode;
  /** Localized problems with a reviewer's own prompt, by position. */
  reviewerMessages?: Readonly<Record<number, readonly string[]>>;
}

function PreviewBox({ state }: { state: PreviewState | undefined }) {
  const { t } = useTranslation("factoryRecipe");
  if (!state) return null;
  if (state.kind === "loading") {
    return (
      <p className={styles.hint} role="status">
        {t("preview.loading")}
      </p>
    );
  }
  if (state.kind === "error") {
    return (
      <p className={styles.issue} role="alert">
        {t("preview.error", { message: state.message })}
      </p>
    );
  }
  return (
    <div className={styles.preview}>
      {state.preview.unknown_vars.length > 0 && (
        <p className={styles.warning} role="status">
          {t("preview.unknown_vars", { names: state.preview.unknown_vars.join(", ") })}
        </p>
      )}
      <pre className={styles.previewText} data-field="preview.text">
        {state.preview.text}
      </pre>
    </div>
  );
}

function Messages({ items }: { items: readonly string[] }) {
  return (
    <>
      {items.map((m) => (
        <p key={m} className={styles.issue} role="alert">
          {m}
        </p>
      ))}
    </>
  );
}

/**
 * One role of the recipe: what it is called and when the lead picks it, who
 * runs it (with fallbacks, and for a review role the merge step several
 * reviewers need), its permission level, timeout and prompt. Problems the
 * backend found sit under the field they concern.
 */
export function RoleEditor({
  role,
  onChange,
  onRemove,
  registry,
  builtins,
  skills,
  messages,
  onPreview,
  previews,
  reviewExtra,
  reviewerMessages,
}: RoleEditorProps) {
  const { t } = useTranslation("factoryRecipe");
  const id = useId();
  const review = isReviewKind(role.kind);
  const lead = role.kind === "lead";
  const f = role.id;

  const setAgents = (agents: RecipeAgent[]) => onChange({ ...role, agents });
  const setFallback = (fallback: RecipeAgent[]) => onChange({ ...role, fallback });
  const agentLabel = (n: number) =>
    role.agents.length > 1 ? t("agent.label_numbered", { role: role.label || role.id, n: n + 1 }) : t("agent.label", { role: role.label || role.id });
  const mayFanOut = role.kind === "review";
  const merge = role.merge;
  const defaultPrompt = t(`prompt.default_${role.kind}`);

  return (
    <section className={styles.role} aria-label={role.label || role.id} data-role={role.id}>
      <header className={styles.roleHead}>
        <div className={styles.roleTitle}>
          <label className={styles.fieldLabel} htmlFor={`${id}-label`}>
            {t("role.label")}
          </label>
          <input
            id={`${id}-label`}
            className={styles.input}
            data-field={`${f}.label`}
            value={role.label}
            onChange={(e) => onChange({ ...role, label: e.target.value })}
          />
        </div>
        <div className={styles.roleMeta}>
          <span className={styles.badge}>{t(`kind.${role.kind}`)}</span>
          <code className={styles.roleId} data-field={`${f}.id`}>
            {role.id}
          </code>
          {onRemove && (
            <button
              type="button"
              className={styles.iconBtn}
              data-field={`${f}.remove`}
              onClick={onRemove}
              aria-label={t("role.remove", { role: role.label || role.id })}
              title={t("role.remove", { role: role.label || role.id })}
            >
              <Icon name="delete" size={14} />
            </button>
          )}
        </div>
      </header>
      <Messages items={messages.id} />

      {!lead && (
        <div>
          <label className={styles.fieldLabel} htmlFor={`${id}-use`}>
            {t("role.use_when")}
          </label>
          <textarea
            id={`${id}-use`}
            className={styles.textarea}
            data-field={`${f}.use_when`}
            rows={2}
            value={role.use_when}
            onChange={(e) => onChange({ ...role, use_when: e.target.value })}
          />
          <p className={styles.hint}>{t("role.use_when_hint")}</p>
        </div>
      )}

      {mayFanOut ? (
        <ReviewPanelSection
          role={role}
          onChange={onChange}
          registry={registry}
          issues={messages.agents}
          agentLabel={agentLabel}
          builtins={builtins}
          skills={skills}
          reviewerMessages={reviewerMessages}
        />
      ) : (
        <div className={styles.block}>
          <h4 className={styles.blockTitle}>{t("role.agents")}</h4>
          <p className={styles.hint}>{t("role.agents_hint")}</p>
          {role.agents.map((agent, i) => (
            <AgentRow
              key={i}
              agent={agent}
              label={agentLabel(i)}
              field={`${f}.agents.${i}`}
              registry={registry}
              onChange={(next) => setAgents(role.agents.map((a, j) => (j === i ? next : a)))}
              onRemove={
                role.agents.length > 1 ? () => setAgents(role.agents.filter((_, j) => j !== i)) : undefined
              }
            />
          ))}
          <Messages items={messages.agents} />
        </div>
      )}

      {!lead && (
        <div className={styles.block}>
          <h4 className={styles.blockTitle}>{t("role.fallback")}</h4>
          <p className={styles.hint}>{t("role.fallback_hint")}</p>
          {role.fallback.map((agent, i) => (
            <AgentRow
              key={i}
              agent={agent}
              label={t("agent.label_fallback", { role: role.label || role.id, n: i + 1 })}
              field={`${f}.fallback.${i}`}
              registry={registry}
              onChange={(next) => setFallback(role.fallback.map((a, j) => (j === i ? next : a)))}
              onRemove={() => setFallback(role.fallback.filter((_, j) => j !== i))}
            />
          ))}
          <button
            type="button"
            className={styles.btn}
            data-field={`${f}.fallback.add`}
            onClick={() => setFallback([...role.fallback, emptyAgent()])}
          >
            {t("role.add_fallback")}
          </button>
        </div>
      )}

      {mayFanOut && (
        <div className={styles.block}>
          <h4 className={styles.blockTitle}>{t("role.merge")}</h4>
          <p className={styles.hint}>{t("role.merge_hint")}</p>
          <p className={styles.hint}>{t("role.merge_dissent_hint")}</p>
          {merge ? (
            <>
              <AgentRow
                agent={merge.agent}
                label={t("agent.label_merge", { role: role.label || role.id })}
                field={`${f}.merge.agent`}
                registry={registry}
                onChange={(agent) => onChange({ ...role, merge: { ...merge, agent } })}
              />
              <PromptSourceEditor
                prompt={merge.prompt}
                onChange={(prompt) => onChange({ ...role, merge: { ...merge, prompt } })}
                builtins={builtins}
                skills={skills}
                field={`${f}.merge.prompt`}
                defaultHint={t("prompt.default_merge_review")}
                messages={messages.merge}
                onPreview={() => onPreview(true)}
                previewLabel={t("preview.button_merge")}
              />
              <PreviewBox state={previews.merge} />
              {role.agents.length <= 1 && (
                <button
                  type="button"
                  className={styles.btn}
                  data-field={`${f}.merge.remove`}
                  onClick={() => onChange({ ...role, merge: null })}
                >
                  {t("role.remove_merge")}
                </button>
              )}
            </>
          ) : (
            <>
              <button
                type="button"
                className={styles.btn}
                data-field={`${f}.merge.add`}
                onClick={() => onChange({ ...role, merge: newMerge() })}
              >
                {t("role.add_merge")}
              </button>
              <Messages items={messages.merge} />
            </>
          )}
        </div>
      )}

      {reviewExtra}

      <div className={styles.row}>
        <div className={styles.agentField}>
          <label className={styles.fieldLabel} htmlFor={`${id}-perm`}>
            {t("role.permission")}
          </label>
          {review ? (
            <>
              <div className={styles.fixedValue} data-field={`${f}.permission`}>
                {t("role.permission_review")}
              </div>
              <p className={styles.hint}>{t("role.permission_review_hint")}</p>
            </>
          ) : lead ? (
            <>
              <div className={styles.fixedValue} data-field={`${f}.permission`}>
                {t("role.permission_lead")}
              </div>
              <p className={styles.hint}>{t("role.permission_lead_hint")}</p>
              {!leadPermissionOk(role.permission) && (
                <button
                  type="button"
                  className={styles.btn}
                  data-field={`${f}.permission.fix`}
                  onClick={() => onChange({ ...role, permission: LEAD_PERMISSION })}
                >
                  {t("role.permission_lead_fix", { level: role.permission })}
                </button>
              )}
            </>
          ) : (
            <select
              id={`${id}-perm`}
              className={styles.select}
              data-field={`${f}.permission`}
              value={role.permission}
              onChange={(e) => onChange({ ...role, permission: e.target.value })}
            >
              <option value="">
                {t("role.permission_default", { level: t(`level.${defaultPermission(role.kind)}`) })}
              </option>
              {ROLE_PERMISSIONS.map((p) => (
                <option key={p} value={p}>
                  {t(`level.${p}`)}
                </option>
              ))}
              {role.permission !== "" && !(ROLE_PERMISSIONS as readonly string[]).includes(role.permission) && (
                <option value={role.permission}>{role.permission}</option>
              )}
            </select>
          )}
          <Messages items={messages.permission} />
        </div>
        <div className={styles.agentField}>
          <label className={styles.fieldLabel} htmlFor={`${id}-timeout`}>
            {t("role.timeout")}
          </label>
          <input
            id={`${id}-timeout`}
            className={styles.input}
            type="number"
            min={1}
            step={1}
            data-field={`${f}.timeout`}
            value={role.timeout_minutes ?? ""}
            placeholder={t("role.timeout_placeholder")}
            onChange={(e) => onChange({ ...role, timeout_minutes: parseTimeout(e.target.value) })}
          />
          <p className={styles.hint}>{t("role.timeout_hint")}</p>
          <Messages items={messages.timeout} />
        </div>
      </div>

      <div className={styles.block}>
        <h4 className={styles.blockTitle}>{t("role.prompt")}</h4>
        <PromptSourceEditor
          prompt={role.prompt}
          onChange={(prompt) => onChange({ ...role, prompt })}
          builtins={builtins}
          skills={skills}
          field={`${f}.prompt`}
          defaultHint={defaultPrompt}
          messages={messages.prompt}
          onPreview={() => onPreview(false)}
        />
        <PreviewBox state={previews.prompt} />
      </div>
    </section>
  );
}
