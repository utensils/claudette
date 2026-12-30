import { useState } from "react";
import { useTranslation } from "react-i18next";
import { writeText as clipboardWriteText } from "@tauri-apps/plugin-clipboard-manager";
import type { RepoLuaWorkflowInfo } from "../../../types/workflowDefinitions";
import { Button, Icon, Surface } from "../../ui";
import { reveal } from "../reveal";
import styles from "./Workflows.module.css";

/** A repository's Lua factory policy: read only, and not one of the workflows. */
export function RepoPolicy({ policy, onCopied }: { policy: RepoLuaWorkflowInfo; onCopied: () => void }) {
  const { t } = useTranslation("workflows");
  const [shown, setShown] = useState(false);
  const copy = () => {
    void clipboardWriteText(policy.source).catch(() =>
      navigator.clipboard?.writeText(policy.source).catch(() => {}),
    );
    onCopied();
  };
  return (
    <Surface className={styles.policy} data-testid="repo-lua-workflow-card">
      <div className={styles.policyHead}>
        <div>
          <h3 className={styles.policyTitle}>{t("policy.title")}</h3>
          <p className={styles.hint}>{t("policy.hint")}</p>
          <p className={styles.path}>{reveal([policy.origin, ...(policy.summary?.hooks ?? [])].join(" · "))}</p>
        </div>
        <div className={styles.actions}>
          <Button size="sm" variant="ghost" aria-expanded={shown} onClick={() => setShown((v) => !v)}>
            <Icon name="code" size={14} />
            <span>{shown ? t("policy.hide") : t("policy.view")}</span>
          </Button>
          <Button size="sm" variant="ghost" onClick={copy}>
            <Icon name="copy" size={14} />
            <span>{t("policy.copy")}</span>
          </Button>
        </div>
      </div>
      {policy.error && (
        <p role="alert" className={styles.error}>
          {t("policy.invalid", { message: reveal(policy.error) })}
        </p>
      )}
      {shown && (
        <pre className={styles.code} tabIndex={0}>
          {reveal(policy.source)}
        </pre>
      )}
    </Surface>
  );
}
