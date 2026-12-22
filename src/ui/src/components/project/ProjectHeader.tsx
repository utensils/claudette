import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button, Icon } from "../ui";
import { RepoIcon } from "../shared/RepoIcon";
import { useAppStore } from "../../stores/useAppStore";
import { getRepoWebUrl, openUrl } from "../../services/tauri";
import type { Repository } from "../../types/repository";
import styles from "./ProjectPage.module.css";

const PROVIDER_NAMES: Record<string, string> = { github: "GitHub", gitlab: "GitLab" };

interface ProjectHeaderProps {
  repo: Repository;
  /** Resolved SCM provider plugin; the "open on provider" button needs one. */
  provider: string | null | undefined;
  onNewWorkspace: () => void;
  creating: boolean;
  /** False when the start card below already holds the primary button. */
  primary: boolean;
}

export function ProjectHeader({ repo, provider, onNewWorkspace, creating, primary }: ProjectHeaderProps) {
  const { t } = useTranslation();
  const openSettings = useAppStore((s) => s.openSettings);
  const defaultBranch = useAppStore((s) => s.defaultBranches[repo.id]);
  const branch = (repo.base_branch ?? defaultBranch)?.replace(/^origin\//, "");
  const webUrl = useRepoWebUrl(provider ? repo.id : null);
  const providerName = provider ? PROVIDER_NAMES[provider] : undefined;
  const openLabel = providerName
    ? t("project_open_on", { provider: providerName })
    : t("project_open_on_web");

  return (
    <header className={styles.header}>
      <div className={styles.headerText}>
        <h1 className={styles.title}>
          {repo.icon ? (
            <RepoIcon icon={repo.icon} size={16} className={styles.titleIcon} />
          ) : (
            <Icon name="repository" className={styles.titleIcon} />
          )}
          <span className={styles.titleName}>{repo.name}</span>
        </h1>
        <span className={styles.meta}>
          <span className={styles.path} title={repo.path}>
            {repo.path}
          </span>
          {branch && (
            <span className={styles.branch}>{t("project_branches_from", { branch })}</span>
          )}
        </span>
      </div>
      <div className={styles.actions}>
        {webUrl && (
          <Button
            aria-label={openLabel}
            title={openLabel}
            icon={<Icon name="open-external" size={14} />}
            onClick={() => void openUrl(webUrl)}
          />
        )}
        <Button
          aria-label={t("project_settings")}
          title={t("project_settings")}
          icon={<Icon name="settings" size={14} />}
          onClick={() => openSettings(`repo:${repo.id}`)}
        />
        <Button
          variant={primary ? "primary" : "secondary"}
          icon={<Icon name="add" size={14} />}
          onClick={onNewWorkspace}
          disabled={creating || !repo.path_valid}
        >
          {t("project_new_workspace")}
        </Button>
      </div>
    </header>
  );
}

function useRepoWebUrl(repoId: string | null): string | null {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    if (!repoId) return;
    let cancelled = false;
    getRepoWebUrl(repoId)
      .then((next) => {
        if (!cancelled) setUrl(next);
      })
      .catch(() => {
        // No button is the fallback; nothing for the user to act on.
      });
    return () => {
      cancelled = true;
    };
  }, [repoId]);
  return repoId ? url : null;
}
