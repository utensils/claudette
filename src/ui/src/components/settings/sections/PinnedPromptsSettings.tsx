import { useTranslation } from "react-i18next";
import styles from "../Settings.module.css";
import { PinnedPromptsManager } from "./PinnedPromptsManager";

export function PinnedPromptsSettings({ repoId = null }: { repoId?: string | null }) {
  const { t } = useTranslation("settings");
  return (
    <div>
      <h2 className={styles.sectionTitle}>{t("nav_pinned_prompts_sentence")}</h2>
      <p className={styles.fieldHint} style={{ marginBottom: 24 }}>
        {t("pinned_prompts_global_description")}
      </p>
      <PinnedPromptsManager scope={repoId ? { kind: "repo", repoId } : { kind: "global" }} />
    </div>
  );
}
