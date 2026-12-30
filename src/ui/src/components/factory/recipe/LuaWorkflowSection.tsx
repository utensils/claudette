import { useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  simulateLuaWorkflow,
  validateLuaWorkflow,
  type LuaWorkflowSummary,
  type WorkflowSimulationOutput,
} from "../../../services/tauri/appChat";
import { useAppStore } from "../../../stores/useAppStore";
import type { Recipe } from "../../../types/factory";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { Button, Icon } from "../../ui";
import styles from "./LuaWorkflowSection.module.css";

const STARTER_LUA_POLICY = `return {
  select_worker = function(ctx)
    if ctx.task.risk == "risky" or ctx.task.attempt >= 2 then
      return { effort = "high", reason = "Escalate risky tasks and retries" }
    end
    return nil
  end,

  select_review = function(ctx)
    if ctx.diff.matches("**/migrations/**") or ctx.diff.matches("src/auth/**") then
      return { auto_rounds = 2, require_owner_approval = true, reason = "Sensitive path" }
    end
    return nil
  end,
}`;

interface LuaWorkflowSectionProps {
  recipe: Recipe;
  onChange: (next: Recipe) => void;
  readOnly?: boolean;
}

/**
 * Collapsible editor for a factory recipe's optional Luau workflow policy
 * (`recipe.workflow_lua`), with live sandbox validation, one-click dry-run
 * simulation, and a handoff to Claudette Chat.
 */
export function LuaWorkflowSection({
  recipe,
  onChange,
  readOnly = false,
}: LuaWorkflowSectionProps) {
  const { t } = useTranslation("factoryRecipe");
  const id = useId();
  const luaSource = recipe.workflow_lua ?? "";
  const hasLua = luaSource.trim().length > 0;
  const [expanded, setExpanded] = useState(hasLua);
  const [summary, setSummary] = useState<LuaWorkflowSummary | null>(null);
  const [validationError, setValidationError] = useState<string | null>(null);
  const [simulating, setSimulating] = useState(false);
  const [simResult, setSimResult] = useState<WorkflowSimulationOutput[] | null>(null);
  const [simError, setSimError] = useState<string | null>(null);

  useEffect(() => {
    if (!hasLua) {
      setSummary(null);
      setValidationError(null);
      setSimResult(null);
      setSimError(null);
      return;
    }
    let cancelled = false;
    const timer = window.setTimeout(() => {
      validateLuaWorkflow(luaSource, recipe)
        .then((res) => {
          if (!cancelled) {
            setSummary(res);
            setValidationError(null);
          }
        })
        .catch((err) => {
          if (!cancelled) {
            setSummary(null);
            setValidationError(factoryErrorMessage(err));
          }
        });
    }, 250);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [hasLua, luaSource, recipe]);

  const setLua = (next: string) => {
    const trimmed = next.trim();
    onChange({
      ...recipe,
      workflow_lua: trimmed.length === 0 ? null : next,
    });
  };

  const unused = summary?.unused ?? [];
  /** Put the guidance and roles the script returns into the recipe, which is what runs. */
  const applyToRecipe = () => {
    if (!summary) return;
    onChange({
      ...recipe,
      guidance: summary.guidance ?? recipe.guidance,
      roles: summary.recipe?.roles ?? recipe.roles,
    });
  };

  const runDryRun = async () => {
    if (!hasLua) return;
    setSimulating(true);
    setSimError(null);
    try {
      const outputs = await simulateLuaWorkflow(
        luaSource,
        [
          {
            name: "Risky auth change",
            select_worker: {
              task: {
                id: "sample-1",
                title: "Update auth middleware",
                spec: "Sample risky task",
                risk: "risky",
                hot_files: ["src/auth/mod.rs"],
                stage: "in_flight",
                attempt: 1,
              },
            },
            select_review: {
              task: {
                id: "sample-1",
                title: "Update auth middleware",
                risk: "risky",
              },
              diff: {
                files: ["src/auth/mod.rs"],
                added_lines: 120,
                removed_lines: 30,
              },
              round: 1,
            },
            after_review: {
              task: { id: "sample-1", title: "Update auth middleware", risk: "risky" },
              round: 1,
              auto_rounds: 2,
              verdict: "changes_requested",
              findings: { p0: 0, p1: 1, p2: 0, blocking: 1, total: 1 },
              diff: { orig_lines: 150, fix_lines: 20, files: ["src/auth/mod.rs"] },
            },
          },
        ],
        recipe,
      );
      setSimResult(outputs);
    } catch (err) {
      setSimResult(null);
      setSimError(factoryErrorMessage(err));
    } finally {
      setSimulating(false);
    }
  };

  return (
    <section className={styles.section} data-testid="lua-workflow-section">
      <div className={styles.header}>
        <button
          type="button"
          className={styles.toggle}
          aria-expanded={expanded}
          onClick={() => setExpanded((v) => !v)}
          data-field="lua-workflow.toggle"
        >
          <Icon name={expanded ? "chevron-down" : "chevron-right"} size={14} />
          <Icon name="code" size={14} />
          <span>{t("lua.title", "Lua workflow policy")}</span>
        </button>
        <div className={styles.badges}>
          {summary?.hooks.map((hook) => (
            <span key={hook} className={styles.badge}>
              {hook}
            </span>
          ))}
          {!hasLua && (
            <span className={styles.hint}>{t("lua.none", "None configured")}</span>
          )}
        </div>
      </div>

      {expanded && (
        <>
          <p className={styles.hint}>
            {t(
              "lua.hint",
              "Optional sandboxed Luau script returning guidance, roles, select_worker, select_review, or after_review hooks.",
            )}
          </p>
          <label className={styles.hint} htmlFor={`${id}-lua`}>
            {t("lua.source_label", "Luau policy source")}
          </label>
          <textarea
            id={`${id}-lua`}
            className={styles.codeInput}
            data-field="workflow_lua"
            rows={10}
            spellCheck={false}
            disabled={readOnly}
            placeholder={STARTER_LUA_POLICY}
            value={luaSource}
            onChange={(e) => setLua(e.target.value)}
          />

          <div className={styles.actions}>
            {!readOnly && !hasLua && (
              <Button
                size="sm"
                data-field="lua-workflow.insert-starter"
                onClick={() => setLua(STARTER_LUA_POLICY)}
              >
                {t("lua.insert_starter", "Insert starter policy")}
              </Button>
            )}
            {hasLua && (
              <Button
                size="sm"
                disabled={simulating || Boolean(validationError)}
                data-field="lua-workflow.simulate"
                onClick={() => void runDryRun()}
              >
                {simulating
                  ? t("lua.simulating", "Simulating…")
                  : t("lua.simulate", "Dry-run simulate")}
              </Button>
            )}
            {!readOnly && unused.length > 0 && (
              <Button size="sm" data-field="lua-workflow.apply" onClick={applyToRecipe}>
                {t("lua.apply", { fields: unused.join(", ") })}
              </Button>
            )}
            {!readOnly && hasLua && (
              <Button
                size="sm"
                variant="ghost"
                data-field="lua-workflow.clear"
                onClick={() => setLua("")}
              >
                {t("lua.clear", "Remove policy")}
              </Button>
            )}
            <Button
              size="sm"
              variant="ghost"
              data-field="lua-workflow.chat"
              onClick={() => useAppStore.getState().openClaudetteChatDrawer()}
            >
              <Icon name="workflow" size={14} />
              <span>{t("lua.ask_chat", "Design in Claudette Chat")}</span>
            </Button>
            {hasLua && summary && !validationError && unused.length === 0 && (
              <span className={styles.statusOk} role="status">
                {t("lua.valid", "Valid Luau policy")}
              </span>
            )}
          </div>

          {validationError && (
            <p className={styles.statusErr} role="alert" data-field="lua-workflow.error">
              {validationError}
            </p>
          )}
          {simError && (
            <p className={styles.statusErr} role="alert">
              {simError}
            </p>
          )}
          {simResult && (
            <pre className={styles.simOutput} data-testid="lua-workflow-sim-output">
              {JSON.stringify(simResult, null, 2)}
            </pre>
          )}
        </>
      )}
    </section>
  );
}
