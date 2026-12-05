import { useTranslation } from "react-i18next";
import { PinnedPromptsManager } from "./PinnedPromptsManager";
import styles from "./PinnedPromptsSettings.module.css";

/**
 * Pinned prompts page. With a repository scope selected it lists that
 * repository's prompts first, then the ones shared by all repositories.
 */
export function PinnedPromptsSettings({
  repoId = null,
  repoPath,
}: {
  repoId?: string | null;
  repoPath?: string;
}) {
  const { t } = useTranslation("settings");
  return (
    <div>
      <h2 className={styles.title}>{t("nav_pinned_prompts_sentence")}</h2>
      <p className={styles.desc}>{t("pinned_prompts_page_desc")}</p>
      <PinnedPromptsManager
        key={repoId ?? "global"}
        scope={repoId ? { kind: "repo", repoId } : { kind: "global" }}
        projectPath={repoPath}
        includeGlobals={repoId !== null}
      />
    </div>
  );
}
