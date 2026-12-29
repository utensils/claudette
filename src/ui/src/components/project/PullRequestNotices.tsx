import { useTranslation } from "react-i18next";
import { Button } from "../ui";
import { isSignInError, providerCli } from "./pullRequestModel";
import { formatAge } from "./relativeAge";
import styles from "./PullRequests.module.css";

export function Notice({
  title,
  lines,
  action,
  onAction,
  alert = false,
}: {
  title: string;
  lines: readonly string[];
  action?: string;
  onAction?: () => void;
  alert?: boolean;
}) {
  return (
    <div className={styles.notice} role={alert ? "alert" : "status"}>
      <span className={styles.noticeTitle}>{title}</span>
      {lines.map((line) => (
        <span key={line} className={styles.noticeLine}>
          {line}
        </span>
      ))}
      {action && (
        <Button variant="secondary" size="sm" onClick={onAction}>
          {action}
        </Button>
      )}
    </div>
  );
}

/** A failed fetch: not signed in, or anything else. `staleSince` is set when
 *  earlier rows are still on screen, and empty when their age is unknown. */
export function FetchErrorNotice({
  error,
  provider,
  staleSince,
  onRetry,
}: {
  error: string;
  provider: string | null;
  staleSince: string | null;
  onRetry: () => void;
}) {
  const { t } = useTranslation();
  const cli = providerCli(provider);
  const signIn = isSignInError(error);
  const age = staleSince ? formatAge(staleSince, (n) => t("time_ago_seconds", { n })) : "";
  const lines: string[] = [];
  if (signIn) {
    lines.push(
      cli
        ? t("pr_signin_body", { provider: cli.name, command: cli.login })
        : t("pr_signin_body_generic"),
    );
  } else if (staleSince === null) {
    lines.push(t("repo_prs_load_failed"));
  }
  if (age) lines.push(t("pr_stale_body", { age }));
  else if (staleSince !== null) lines.push(t("pr_stale_body_unknown"));
  const title = !signIn
    ? t("pr_refresh_failed_title")
    : cli
      ? t("pr_signin_title", { provider: cli.name })
      : t("pr_signin_title_generic");
  return <Notice alert title={title} lines={lines} action={t("repo_retry")} onAction={onRetry} />;
}
