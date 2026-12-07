import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  getAppSetting,
  setAppSetting,
  getGitUsername,
} from "../../../services/tauri";
import { resolveModelSelection } from "../../chat/modelRegistry";
import { useModelRegistry } from "../../chat/useModelRegistry";
import { useAppStore } from "../../../stores/useAppStore";
import { SettingRow, SettingToggle } from "../SettingRow";
import { defaultBool, defaultOf, isKeyModified } from "../registry";
import styles from "../Settings.module.css";

type PrefixMode = "username" | "custom" | "none";

const DEFAULT_CI_PROMPT_PLACEHOLDER = `CI has failed on this branch. Please analyze the failures and fix the issues.

## Failed checks
{{failed_checks}}

## Failure logs
{{failure_logs}}

Branch: {{branch}}
PR: {{pr_title}} ({{pr_url}})

Investigate the failing checks, identify the root cause, and make the necessary code changes to fix the CI failures.`;

const CI_PROMPT_TEMPLATE_VARIABLES = {
  failed_checks: "{{failed_checks}}",
  failure_logs: "{{failure_logs}}",
  branch: "{{branch}}",
  pr_title: "{{pr_title}}",
  pr_url: "{{pr_url}}",
  pr_number: "{{pr_number}}",
  all_checks: "{{all_checks}}",
};

export function GitSettings() {
  const { t } = useTranslation("settings");
  const [prefixMode, setPrefixMode] = useState<PrefixMode>("username");
  const [customPrefix, setCustomPrefix] = useState("");
  const [gitUsername, setGitUsername] = useState<string | null>(null);
  const [deleteBranch, setDeleteBranch] = useState(defaultBool("git_delete_branch_on_archive"));
  const [ciAutoFix, setCiAutoFix] = useState(defaultBool("ci_auto_fix_enabled"));
  const [ciPrompt, setCiPrompt] = useState("");
  const [ciCooldown, setCiCooldown] = useState(defaultOf("ci_auto_fix_cooldown_seconds"));
  const [persistedCiCooldown, setPersistedCiCooldown] = useState(
    defaultOf("ci_auto_fix_cooldown_seconds"),
  );
  const [ciModel, setCiModel] = useState("");
  const [ciModelProvider, setCiModelProvider] = useState("");
  const [error, setError] = useState<string | null>(null);
  const projectViewIssuesPrsEnabled = useAppStore(
    (s) => s.projectViewIssuesPrsEnabled,
  );
  const setProjectViewIssuesPrsEnabled = useAppStore(
    (s) => s.setProjectViewIssuesPrsEnabled,
  );
  // Use the gated registry hook so the CI auto-fix model picker
  // applies the same `codexEnabled` / Claude-OAuth filters as
  // every other chat-side model selector. Saving a model the Rust
  // resolver later rejects would leave auto-fix sessions silently
  // failing at send time.
  const modelRegistry = useModelRegistry();
  const selectedCiModel = ciModel
    ? ciModelProvider
      ? `${ciModelProvider}/${ciModel}`
      : ciModel
    : "";

  useEffect(() => {
    getGitUsername()
      .then(setGitUsername)
      .catch(() => setGitUsername(null));
    getAppSetting("git_branch_prefix_mode")
      .then((val) => {
        if (val === "custom" || val === "none" || val === "username") {
          setPrefixMode(val);
        }
      })
      .catch(() => {});
    getAppSetting("git_branch_prefix_custom")
      .then((val) => {
        if (val) setCustomPrefix(val);
      })
      .catch(() => {});
    getAppSetting("git_delete_branch_on_archive")
      .then((val) => setDeleteBranch(val === "true"))
      .catch(() => {});
    getAppSetting("ci_auto_fix_enabled")
      .then((val) => setCiAutoFix(val === "true"))
      .catch(() => {});
    getAppSetting("ci_auto_fix_prompt")
      .then((val) => { if (val) setCiPrompt(val); })
      .catch(() => {});
    getAppSetting("ci_auto_fix_cooldown_seconds")
      .then((val) => {
        if (val) {
          setCiCooldown(val);
          setPersistedCiCooldown(val);
        }
      })
      .catch(() => {});
    getAppSetting("ci_auto_fix_model")
      .then((val) => { if (val) setCiModel(val); })
      .catch(() => {});
    getAppSetting("ci_auto_fix_model_provider")
      .then((val) => { if (val) setCiModelProvider(val); })
      .catch(() => {});
  }, []);

  const handleModeChange = async (mode: PrefixMode) => {
    setPrefixMode(mode);
    try {
      setError(null);
      await setAppSetting("git_branch_prefix_mode", mode);
    } catch (e) {
      setError(String(e));
    }
  };

  const handleCustomPrefixBlur = async () => {
    try {
      setError(null);
      await setAppSetting("git_branch_prefix_custom", customPrefix);
    } catch (e) {
      setError(String(e));
    }
  };

  const handleDeleteBranchToggle = async () => {
    const next = !deleteBranch;
    setDeleteBranch(next);
    try {
      setError(null);
      await setAppSetting(
        "git_delete_branch_on_archive",
        next ? "true" : "false"
      );
    } catch (e) {
      setDeleteBranch(!next);
      setError(String(e));
    }
  };

  const handleCiAutoFixToggle = async () => {
    const next = !ciAutoFix;
    setCiAutoFix(next);
    try {
      setError(null);
      await setAppSetting("ci_auto_fix_enabled", next ? "true" : "false");
    } catch (e) {
      setCiAutoFix(!next);
      setError(String(e));
    }
  };

  const handleProjectViewIssuesPrsToggle = async () => {
    const next = !projectViewIssuesPrsEnabled;
    setProjectViewIssuesPrsEnabled(next);
    try {
      setError(null);
      await setAppSetting(
        "project_view_issues_prs_enabled",
        next ? "true" : "false",
      );
    } catch (e) {
      setProjectViewIssuesPrsEnabled(!next);
      setError(String(e));
    }
  };

  const handleCiPromptBlur = async () => {
    try {
      setError(null);
      await setAppSetting("ci_auto_fix_prompt", ciPrompt);
    } catch (e) {
      setError(String(e));
    }
  };

  const handleCiPromptReset = async () => {
    const previous = ciPrompt;
    setCiPrompt("");
    try {
      setError(null);
      await setAppSetting("ci_auto_fix_prompt", "");
    } catch (e) {
      setCiPrompt(previous);
      setError(String(e));
    }
  };

  const handleCiModelChange = async (value: string) => {
    const prevModel = ciModel;
    const prevProvider = ciModelProvider;
    if (!value) {
      setCiModel("");
      setCiModelProvider("");
      try {
        setError(null);
        await Promise.all([
          setAppSetting("ci_auto_fix_model", ""),
          setAppSetting("ci_auto_fix_model_provider", ""),
        ]);
      } catch (e) {
        setCiModel(prevModel);
        setCiModelProvider(prevProvider);
        setError(String(e));
      }
      return;
    }

    const selected = resolveModelSelection(modelRegistry, value);
    if (!selected) return;
    const nextProvider = selected.providerId ?? "";
    setCiModel(selected.id);
    setCiModelProvider(nextProvider);
    try {
      setError(null);
      await Promise.all([
        setAppSetting("ci_auto_fix_model", selected.id),
        setAppSetting("ci_auto_fix_model_provider", nextProvider),
      ]);
    } catch (e) {
      setCiModel(prevModel);
      setCiModelProvider(prevProvider);
      setError(String(e));
    }
  };

  const handleCiCooldownBlur = async () => {
    const parsed = parseInt(ciCooldown, 10);
    const clamped = Math.max(60, Math.min(3600, isNaN(parsed) ? 300 : parsed));
    setCiCooldown(String(clamped));
    try {
      setError(null);
      await setAppSetting("ci_auto_fix_cooldown_seconds", String(clamped));
      setPersistedCiCooldown(String(clamped));
    } catch (e) {
      setCiCooldown(persistedCiCooldown);
      setError(String(e));
    }
  };

  const handleCiCooldownReset = async () => {
    const dflt = defaultOf("ci_auto_fix_cooldown_seconds");
    const previous = persistedCiCooldown;
    setCiCooldown(dflt);
    try {
      setError(null);
      await setAppSetting("ci_auto_fix_cooldown_seconds", dflt);
      setPersistedCiCooldown(dflt);
    } catch (e) {
      setCiCooldown(previous);
      setError(String(e));
    }
  };

  const usernameLabel = gitUsername
    ? t("git_prefix_username", { username: gitUsername })
    : t("git_prefix_username_no_git");

  return (
    <div>
      <h2 className={styles.sectionTitle}>{t("nav_git_branches")}</h2>

      {error && <div className={styles.error}>{error}</div>}

      <SettingRow
        id="branch-prefix"
        stacked
        label={t("git_branch_prefix")}
        description={t("git_branch_prefix_desc")}
        modified={isKeyModified("git_branch_prefix_mode", prefixMode)}
        onReset={() => void handleModeChange("username")}
      >
          <label className={styles.radioLabel}>
            <input
              type="radio"
              name="prefix-mode"
              checked={prefixMode === "username"}
              onChange={() => handleModeChange("username")}
            />
            <span>{usernameLabel}</span>
          </label>

          <label className={styles.radioLabel}>
            <input
              type="radio"
              name="prefix-mode"
              checked={prefixMode === "custom"}
              onChange={() => handleModeChange("custom")}
            />
            <span>{t("git_prefix_custom")}</span>
          </label>

          {prefixMode === "custom" && (
            <input
              className={`${styles.input} ${styles.customPrefixInput}`}
              value={customPrefix}
              onChange={(e) => setCustomPrefix(e.target.value)}
              onBlur={handleCustomPrefixBlur}
              placeholder={t("git_prefix_placeholder")}
            />
          )}

          <label className={styles.radioLabel}>
            <input
              type="radio"
              name="prefix-mode"
              checked={prefixMode === "none"}
              onChange={() => handleModeChange("none")}
            />
            <span>{t("git_prefix_none")}</span>
          </label>
      </SettingRow>

      <SettingRow
        id="git-delete-branch"
        label={t("git_delete_branch")}
        description={
          <>
            {t("git_delete_branch_desc")}
            {deleteBranch && (
              <div className={styles.gitWarning}>{t("git_delete_warning")}</div>
            )}
          </>
        }
        modified={isKeyModified("git_delete_branch_on_archive", String(deleteBranch))}
        onReset={() => {
          if (deleteBranch !== defaultBool("git_delete_branch_on_archive")) void handleDeleteBranchToggle();
        }}
      >
        <SettingToggle
          checked={deleteBranch}
          label={t("git_delete_branch_aria")}
          onChange={() => void handleDeleteBranchToggle()}
        />
      </SettingRow>

      <h3 className={styles.subsectionTitle}>{t("git_ci_automation_heading")}</h3>

      <SettingRow
        id="ci-auto-fix"
        label={t("git_ci_auto_fix")}
        description={t("git_ci_auto_fix_desc")}
        modified={isKeyModified("ci_auto_fix_enabled", String(ciAutoFix))}
        onReset={() => {
          if (ciAutoFix !== defaultBool("ci_auto_fix_enabled")) void handleCiAutoFixToggle();
        }}
      >
        <SettingToggle
          checked={ciAutoFix}
          label={t("git_ci_auto_fix")}
          onChange={() => void handleCiAutoFixToggle()}
        />
      </SettingRow>

      {ciAutoFix && (
        <>
          <SettingRow
            id="ci-model"
            stacked
            label={t("git_ci_model")}
            description={t("git_ci_model_hint")}
            modified={
              isKeyModified("ci_auto_fix_model", ciModel) ||
              isKeyModified("ci_auto_fix_model_provider", ciModelProvider)
            }
            onReset={() => void handleCiModelChange("")}
          >
            <select
              className={styles.select}
              value={selectedCiModel}
              onChange={(e) => handleCiModelChange(e.target.value)}
            >
              <option value="">{t("git_ci_model_default")}</option>
              {modelRegistry.map((m) => (
                <option key={m.providerQualifiedId ?? m.id} value={m.providerQualifiedId ?? m.id}>
                  {m.providerLabel ? `${m.label} (${m.providerLabel})` : m.label}
                </option>
              ))}
            </select>
          </SettingRow>

          <SettingRow
            id="ci-prompt"
            stacked
            label={t("git_ci_prompt_template")}
            description={t("git_ci_prompt_template_hint", CI_PROMPT_TEMPLATE_VARIABLES)}
            modified={isKeyModified("ci_auto_fix_prompt", ciPrompt)}
            onReset={() => void handleCiPromptReset()}
          >
            <textarea
              className={styles.textarea}
              value={ciPrompt}
              onChange={(e) => setCiPrompt(e.target.value)}
              onBlur={handleCiPromptBlur}
              placeholder={DEFAULT_CI_PROMPT_PLACEHOLDER}
              rows={10}
            />
          </SettingRow>

          <SettingRow
            id="ci-cooldown"
            label={t("git_ci_cooldown")}
            description={t("git_ci_cooldown_hint")}
            modified={isKeyModified("ci_auto_fix_cooldown_seconds", persistedCiCooldown)}
            onReset={() => void handleCiCooldownReset()}
          >
            <input
              className={styles.input}
              type="number"
              min={60}
              max={3600}
              value={ciCooldown}
              onChange={(e) => setCiCooldown(e.target.value)}
              onBlur={handleCiCooldownBlur}
            />
          </SettingRow>
        </>
      )}

      <h3 className={styles.subsectionTitle}>
        {t("git_project_view_section")}
      </h3>

      <SettingRow
        id="project-view-issues-prs"
        label={t("git_project_view_issues_prs")}
        description={t("git_project_view_issues_prs_desc")}
        modified={isKeyModified("project_view_issues_prs_enabled", String(projectViewIssuesPrsEnabled))}
        onReset={() => {
          if (projectViewIssuesPrsEnabled) void handleProjectViewIssuesPrsToggle();
        }}
      >
        <SettingToggle
          checked={projectViewIssuesPrsEnabled}
          label={t("git_project_view_issues_prs_aria")}
          onChange={() => void handleProjectViewIssuesPrsToggle()}
        />
      </SettingRow>
    </div>
  );
}
