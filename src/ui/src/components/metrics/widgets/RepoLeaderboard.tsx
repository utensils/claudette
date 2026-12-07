import type { CSSProperties } from "react";
import { useTranslation } from "react-i18next";
import styles from "../metrics.module.css";
import { useAppStore } from "../../../stores/useAppStore";
import { RepoIcon } from "../../shared/RepoIcon";
import { formatTokens } from "../../chat/formatTokens";
import { formatCost } from "../../../utils/format";

export function RepoLeaderboard() {
  const { t } = useTranslation();
  const { t: td } = useTranslation("dashboard");
  const rows = useAppStore((s) => s.analyticsMetrics?.repoLeaderboard);
  const repositories = useAppStore((s) => s.repositories);
  const repoMap = new Map(repositories.map((r) => [r.id, r]));
  const maxSessions = rows?.reduce((m, r) => Math.max(m, r.sessions), 0) ?? 0;

  return (
    <div className={styles.panel}>
      <h3 className={styles.panelTitle}>{t("metrics_leaderboard")}</h3>
      {!rows || rows.length === 0 ? (
        <div className={styles.empty}>{t("metrics_no_data")}</div>
      ) : (
        <div className={styles.tableWrap}>
          <table className={styles.repoTable}>
            <thead>
              <tr>
                <th scope="col" className={styles.repoCol}>{td("repo_col_repository")}</th>
                <th scope="col">{td("repo_col_sessions")}</th>
                <th scope="col">{td("repo_col_commits")}</th>
                <th scope="col">{td("repo_col_tokens")}</th>
                <th scope="col">{td("repo_col_cost")}</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((row) => {
                const repo = repoMap.get(row.repositoryId);
                const share = maxSessions === 0 ? 0 : (row.sessions / maxSessions) * 100;
                return (
                  <tr key={row.repositoryId}>
                    <th scope="row" className={styles.repoCol}>
                      <span className={styles.repoName}>
                        {repo?.icon ? (
                          <RepoIcon icon={repo.icon} size={12} className={styles.repoIcon} />
                        ) : null}
                        {repo?.name ?? t("metrics_unknown_repo")}
                      </span>
                      <span className={styles.shareTrack} aria-hidden="true">
                        <span
                          className={styles.shareFill}
                          style={{ "--p": `${share}%` } as CSSProperties}
                        />
                      </span>
                    </th>
                    <td>{row.sessions}</td>
                    <td>{row.commits}</td>
                    <td className={styles.cellMuted}>
                      {formatTokens(row.totalInputTokens + row.totalOutputTokens)}
                    </td>
                    <td>{formatCost(row.totalCostUsd)}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}
