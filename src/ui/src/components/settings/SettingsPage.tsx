import { lazy, Suspense, useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { leaveSettingsSection } from "../../hooks/useSettingsLeaveGuard";
import { useAppStore } from "../../stores/useAppStore";
import { SettingsSidebar } from "./SettingsSidebar";
import { SettingsToolbar, type SettingsScope } from "./SettingsToolbar";
import { SettingsSearchResults } from "./SettingsSearchResults";
import { BoundedScrollPane } from "../shared/BoundedScrollPane";
import {
  SETTINGS_GROUPS,
  asTranslate,
  findSetting,
  highlightTargets,
  groupOfSection,
  modifiedCountBySection,
  modifiedSettings,
  searchRegistry,
  sectionHasRepoScope,
} from "./registry";
import { resetRegistrySetting, useStoredSettings } from "./useStoredSettings";
import styles from "./Settings.module.css";
import pageStyles from "./SettingsPage.module.css";

// Each section is split into its own chunk so cold start doesn't pay for
// settings panels the user may never open. The first navigation into a section
// fetches its chunk; subsequent navigations are cache hits.
const GeneralSettings = lazy(() =>
  import("./sections/GeneralSettings").then((m) => ({ default: m.GeneralSettings })),
);
const AppsSettings = lazy(() =>
  import("./sections/AppsSettings").then((m) => ({ default: m.AppsSettings })),
);
const ModelSettings = lazy(() =>
  import("./sections/ModelSettings").then((m) => ({ default: m.ModelSettings })),
);
const AppearanceSettings = lazy(() =>
  import("./sections/AppearanceSettings").then((m) => ({ default: m.AppearanceSettings })),
);
const NotificationsSettings = lazy(() =>
  import("./sections/NotificationsSettings").then((m) => ({ default: m.NotificationsSettings })),
);
const AutomationSettings = lazy(() =>
  import("./sections/AutomationSettings").then((m) => ({ default: m.AutomationSettings })),
);
const EditorSettings = lazy(() =>
  import("./sections/EditorSettings").then((m) => ({ default: m.EditorSettings })),
);
const EnvironmentSettings = lazy(() =>
  import("./sections/EnvironmentSettings").then((m) => ({
    default: m.EnvironmentSettings,
  })),
);
const DiagnosticsSettings = lazy(() =>
  import("./sections/DiagnosticsSettings").then((m) => ({ default: m.DiagnosticsSettings })),
);
const StorageSettings = lazy(() =>
  import("./sections/StorageSettings").then((m) => ({ default: m.StorageSettings })),
);
const GitSettings = lazy(() =>
  import("./sections/GitSettings").then((m) => ({ default: m.GitSettings })),
);
const FactoriesSettings = lazy(() =>
  import("./sections/FactoriesSettings").then((m) => ({ default: m.FactoriesSettings })),
);
const BotsSettings = lazy(() =>
  import("./sections/BotsSettings").then((m) => ({ default: m.BotsSettings })),
);
const WorkflowsSettings = lazy(() =>
  import("./sections/WorkflowsSettings").then((m) => ({ default: m.WorkflowsSettings })),
);
const RepoSettings = lazy(() =>
  import("./sections/RepoSettings").then((m) => ({ default: m.RepoSettings })),
);
const DocumentsSettings = lazy(() =>
  import("./sections/DocumentsSettings").then((m) => ({ default: m.DocumentsSettings })),
);
const ExperimentalSettings = lazy(() =>
  import("./sections/ExperimentalSettings").then((m) => ({ default: m.ExperimentalSettings })),
);
const PluginsSettings = lazy(() =>
  import("./sections/PluginsSettings").then((m) => ({ default: m.PluginsSettings })),
);
const ClaudeCodePluginsSettings = lazy(() =>
  import("./sections/ClaudeCodePluginsSettings").then((m) => ({
    default: m.ClaudeCodePluginsSettings,
  })),
);
const CommunitySettings = lazy(() =>
  import("./sections/CommunitySettings").then((m) => ({
    default: m.CommunitySettings,
  })),
);
const PinnedPromptsSettings = lazy(() =>
  import("./sections/PinnedPromptsSettings").then((m) => ({
    default: m.PinnedPromptsSettings,
  })),
);
const KeyboardSettings = lazy(() =>
  import("./sections/KeyboardSettings").then((m) => ({
    default: m.KeyboardSettings,
  })),
);
const RelaySettings = lazy(() =>
  import("./sections/RelaySettings").then((m) => ({ default: m.RelaySettings })),
);
const CliSettings = lazy(() =>
  import("./sections/CliSettings").then((m) => ({ default: m.CliSettings })),
);
const HelpSettings = lazy(() =>
  import("./sections/HelpSettings").then((m) => ({
    default: m.HelpSettings,
  })),
);
const ClaudeFlagsSettings = lazy(() =>
  import("./sections/ClaudeFlagsSettings").then((m) => ({
    default: m.ClaudeFlagsSettings,
  })),
);


function SectionContent({
  section,
  scopeRepoId,
  scopeRepoPath,
}: {
  section: string | null;
  /** Repository chosen with the scope switch; null means all repositories. */
  scopeRepoId: string | null;
  scopeRepoPath?: string;
}) {
  if (!section || section === "general") return <GeneralSettings />;
  if (section === "apps") return <AppsSettings />;
  if (section === "models") return <ModelSettings part="providers" />;
  if (section === "new-chat-defaults") return <ModelSettings part="defaults" />;
  if (section === "appearance") return <AppearanceSettings />;
  if (section === "notifications") return <NotificationsSettings />;
  if (section === "automation") return <AutomationSettings />;
  if (section === "editor") return <EditorSettings />;
  if (section === "environment") return <EnvironmentSettings />;
  if (section === "diagnostics") return <DiagnosticsSettings />;
  if (section === "storage") return <StorageSettings />;
  if (section === "git") return <GitSettings />;
  if (section === "factories") return <FactoriesSettings />;
  if (section === "bots") return <BotsSettings />;
  if (section === "workflows") return <WorkflowsSettings />;
  if (section === "keyboard") return <KeyboardSettings />;
  if (section === "cli") return <CliSettings />;
  if (section === "relay") return <RelaySettings />;
  if (section === "claude-flags")
    return <ClaudeFlagsSettings scope={{ kind: "global" }} />;
  if (section === "help") return <HelpSettings />;
  if (section === "pinned-prompts") return <PinnedPromptsSettings repoId={scopeRepoId} repoPath={scopeRepoPath} />;
  if (section === "plugins") return <PluginsSettings />;
  if (section === "claude-code-plugins") return <ClaudeCodePluginsSettings />;
  if (section === "community") return <CommunitySettings />;
  if (section === "documents") return <DocumentsSettings />;
  if (section === "experimental") return <ExperimentalSettings />;
  if (section.startsWith("repo:"))
    return <RepoSettings repoId={section.slice(5)} />;
  return <GeneralSettings />;
}

/** Scroll to a setting row and flash it once the section has rendered it. */
function useRowHighlight(settingId: string | null, onDone: () => void) {
  useEffect(() => {
    if (!settingId) return;
    const targets = highlightTargets(settingId);
    let tries = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let target: HTMLElement | null = null;
    const attempt = () => {
      for (const id of targets) {
        target = document.querySelector<HTMLElement>(`[data-setting-id="${id}"]`);
        if (target) break;
      }
      if (target) {
        target.scrollIntoView?.({ block: "center" });
        target.dataset.highlight = "true";
        timer = setTimeout(() => {
          if (target) delete target.dataset.highlight;
          onDone();
        }, 1800);
        return;
      }
      tries += 1;
      if (tries < 20) timer = setTimeout(attempt, 100);
      else onDone();
    };
    attempt();
    return () => {
      clearTimeout(timer);
      if (target) delete target.dataset.highlight;
    };
  }, [settingId, onDone]);
}

export function SettingsPage() {
  const settingsSection = useAppStore((s) => s.settingsSection);
  const settingsFocus = useAppStore((s) => s.settingsFocus);
  const setSettingsSection = useAppStore((s) => s.setSettingsSection);
  const repositories = useAppStore((s) => s.repositories);
  const activeRepositoryId = useAppStore((s) => {
    const ws = s.workspaces.find((w) => w.id === s.selectedWorkspaceId);
    return ws?.repository_id ?? null;
  });
  const { t } = useTranslation("settings");
  const { t: tCommon } = useTranslation("common");

  const [query, setQuery] = useState("");
  const [modifiedOnly, setModifiedOnly] = useState(false);
  const [scope, setScope] = useState<SettingsScope>("all");
  // Any section change (nav click, /config, a search hit) leaves search mode,
  // so the nav never appears dead while results are still on screen.
  const [seenSection, setSeenSection] = useState(settingsSection);
  if (seenSection !== settingsSection) {
    setSeenSection(settingsSection);
    setQuery("");
    setModifiedOnly(false);
  }
  const [highlightId, setHighlightId] = useState<string | null>(null);
  const clearHighlight = useCallback(() => setHighlightId(null), []);
  useRowHighlight(highlightId, clearHighlight);

  const activeSection = settingsSection ?? "general";
  const { values } = useStoredSettings(`${activeSection}:${query.trim() !== "" || modifiedOnly}`);
  const modifiedCounts = useMemo(() => modifiedCountBySection(values), [values]);
  const modifiedTotal = useMemo(() => modifiedSettings(values).length, [values]);

  // The repository the scope switch names: the active workspace's repository,
  // or the first one when none is open.
  const pageRepoId = settingsSection?.startsWith("repo:") ? settingsSection.slice(5) : null;
  const scopeRepo = useMemo(
    () =>
      repositories.find((r) => r.id === (pageRepoId ?? activeRepositoryId)) ??
      repositories[0] ??
      null,
    [repositories, pageRepoId, activeRepositoryId],
  );

  const searching = query.trim() !== "" || modifiedOnly;
  const tr = useMemo(() => asTranslate(t), [t]);
  const groups = useMemo(
    () => (searching ? searchRegistry(query, values, tr, { modifiedOnly }) : []),
    [searching, query, values, tr, modifiedOnly],
  );

  const open = useCallback(
    (sectionId: string, settingId?: string) => {
      setQuery("");
      setModifiedOnly(false);
      setSettingsSection(sectionId);
      setHighlightId(settingId ?? null);
    },
    [setSettingsSection],
  );

  const reset = useCallback((settingId: string) => {
    const def = findSetting(settingId);
    if (def) void resetRegistrySetting(def);
  }, []);

  // Where the scope switch applies (decision D1): sections with per-repo
  // storage. On a repository page "All repositories" opens the global home of
  // its overrides (Git and branches); on Pinned prompts it widens the list.
  const repoPage = activeSection.startsWith("repo:");
  const showScope = !searching && sectionHasRepoScope(activeSection) && scopeRepo !== null;
  const scopeProp = showScope && scopeRepo
    ? {
        value: (repoPage ? "repo" : scope) as SettingsScope,
        onChange: (next: SettingsScope) => {
          if (repoPage) {
            if (next === "all") setSettingsSection("git");
          } else {
            setScope(next);
          }
        },
        repoName: scopeRepo.name,
      }
    : undefined;

  const groupId = groupOfSection(activeSection);
  const groupLabelKey = SETTINGS_GROUPS.find((g) => g.id === groupId)?.labelKey;
  const wide = !searching && activeSection === "pinned-prompts";

  return (
    <div className={styles.container}>
      <div className={styles.dragRegion} data-tauri-drag-region />
      <SettingsSidebar modifiedCounts={modifiedCounts} />
      <div className={styles.contentArea}>
        <BoundedScrollPane className={styles.content}>
          <div className={wide ? pageStyles.pageWide : pageStyles.page}>
            <SettingsToolbar
              query={query}
              onQueryChange={(next) => {
                // Results take the section's place.
                if (next.trim() === "") setQuery(next);
                else leaveSettingsSection(() => setQuery(next));
              }}
              modifiedOnly={modifiedOnly}
              onModifiedOnlyChange={(next) => {
                leaveSettingsSection(() => setModifiedOnly(next));
              }}
              modifiedTotal={modifiedTotal}
              scope={scopeProp}
              autoFocusSearch={settingsFocus === null}
            />
            {searching ? (
              <SettingsSearchResults
                groups={groups}
                onOpen={open}
                onReset={reset}
                modifiedOnly={modifiedOnly}
              />
            ) : (
              <>
                {groupLabelKey && <span className={pageStyles.eyebrow}>{tr(groupLabelKey)}</span>}
                <Suspense
                  fallback={
                    <div
                      role="status"
                      aria-live="polite"
                      aria-busy="true"
                      style={{ padding: "1rem", color: "var(--text-dim)" }}
                    >
                      {tCommon("loading")}
                    </div>
                  }
                >
                  <SectionContent
                    section={settingsSection}
                    scopeRepoId={scope === "repo" ? (scopeRepo?.id ?? null) : null}
                    scopeRepoPath={scope === "repo" ? scopeRepo?.path : undefined}
                  />
                </Suspense>
              </>
            )}
          </div>
        </BoundedScrollPane>
        <div className={styles.attributionBar}>{t("attribution")}</div>
      </div>
    </div>
  );
}
