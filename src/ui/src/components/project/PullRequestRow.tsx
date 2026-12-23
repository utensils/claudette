import { useState, type CSSProperties } from "react";
import { useTranslation } from "react-i18next";
import { openUrl } from "../../services/tauri";
import { useAppStore } from "../../stores/useAppStore";
import { createWorkspaceOrchestrated } from "../../hooks/useCreateWorkspace";
import { useWorkspaceScmLink } from "../../hooks/useWorkspaceScmLink";
import { formatChurn } from "../../utils/format";
import type { PullRequest } from "../../types/plugin";
import type { ReviewChange } from "../../types/reviewState";
import { useModelRegistry } from "../chat/useModelRegistry";
import { ContextMenu, type ContextMenuItem } from "../shared/ContextMenu";
import { Icon, type IconName } from "../ui";
import { PullRequestPeople } from "./PullRequestPeople";
import { PullRequestWorkspaceSlot } from "./PullRequestWorkspaceSlot";
import {
  checksSummary,
  isWebUrl,
  labelColor,
  reviewSummary,
  type ReviewSummary,
} from "./pullRequestModel";
import { buildModelSubmenuItems, sendToNewWorkspace } from "./sendToNewWorkspace";
import { formatAge } from "./relativeAge";
import { formatTimeAgo } from "./timeAgo";
import styles from "./PullRequests.module.css";

const STATE_ICON = {
  open: { icon: "pull-request", className: styles.success, labelKey: "pr_row_open" },
  draft: { icon: "pr-draft", className: styles.neutral, labelKey: "pr_row_draft" },
  merged: { icon: "merge", className: styles.merged, labelKey: "pr_row_merged" },
  closed: { icon: "pr-closed", className: styles.failure, labelKey: "pr_row_closed" },
} as const satisfies Record<
  PullRequest["state"],
  { icon: IconName; className: string; labelKey: string }
>;

export interface PullRequestRowProps {
  repoId: string;
  pr: PullRequest;
  currentUser: string | null | undefined;
  inReviewQueue: boolean;
  changes: readonly ReviewChange[];
}

export function PullRequestRow({
  repoId,
  pr,
  currentUser,
  inReviewQueue,
  changes,
}: PullRequestRowProps) {
  const { t } = useTranslation();
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  const registry = useModelRegistry();
  const addToast = useAppStore((s) => s.addToast);
  const selectWorkspace = useAppStore((s) => s.selectWorkspace);
  const linked = useWorkspaceScmLink(repoId, "pr", pr.number);
  const state = STATE_ICON[pr.state] ?? STATE_ICON.open;
  const checks = checksSummary(pr);
  const review = reviewSummary(pr, currentUser, inReviewQueue);
  const linkable = isWebUrl(pr.url);
  const branches = `${pr.base} ← ${pr.branch}`;

  const copyUrl = async () => {
    try {
      await navigator.clipboard.writeText(pr.url);
      addToast(t("repo_url_copied"));
    } catch {
      addToast(t("repo_url_copy_failed"));
    }
  };

  // The workspace is created on the repo's default branch, not the PR head
  // (create_workspace takes no branch), so the toast names the branch.
  const newWorkspaceInRepo = async () => {
    try {
      const created = await createWorkspaceOrchestrated(repoId);
      if (created) addToast(t("repo_pr_workspace_ready", { branch: pr.branch }));
    } catch (e) {
      addToast(t("repo_create_failed", { error: e instanceof Error ? e.message : String(e) }));
    }
  };

  const menuItems = (): ContextMenuItem[] => [
    {
      label: t("repo_open_in_browser"),
      onSelect: () => void openUrl(pr.url),
      disabled: !linkable,
    },
    { label: t("repo_copy_url"), onSelect: () => void copyUrl() },
    { label: t("repo_pr_new_workspace_in_repo"), onSelect: () => void newWorkspaceInRepo() },
    { type: "separator" },
    // Kept alongside "Send to new workspace" rather than replacing it.
    ...(linked
      ? ([
          {
            label: t("repo_go_to_workspace", { name: linked.workspaceName }),
            onSelect: () => selectWorkspace(linked.workspaceId),
          },
        ] satisfies ContextMenuItem[])
      : []),
    {
      type: "submenu",
      label: t("repo_send_to_new_workspace"),
      children: buildModelSubmenuItems(registry, async (model) => {
        try {
          await sendToNewWorkspace({
            repoId,
            kind: "pr",
            number: pr.number,
            title: pr.title,
            url: pr.url,
            branch: pr.branch,
            modelId: model.id,
            providerId: model.providerId,
          });
        } catch (e) {
          addToast(t("repo_send_failed", { error: e instanceof Error ? e.message : String(e) }));
        }
      }),
    },
  ];

  return (
    <tr
      onContextMenu={(e) => {
        e.preventDefault();
        setMenu({ x: e.clientX, y: e.clientY });
      }}
    >
      <th scope="row">
        <div className={styles.titleCell}>
          <span className={`${styles.stateIcon} ${state.className}`}>
            <Icon name={state.icon} size={14} label={t(state.labelKey)} />
          </span>
          <div className={styles.titleBody}>
            {linkable ? (
              <button
                type="button"
                role="link"
                dir="auto"
                className={styles.titleLink}
                title={branches}
                onClick={() => void openUrl(pr.url)}
              >
                {pr.title}
              </button>
            ) : (
              <span dir="auto" className={styles.titleText} title={branches}>
                {pr.title}
              </span>
            )}
            <div className={styles.meta}>
              <span className={styles.mono}>#{pr.number}</span>
              {(pr.additions != null || pr.deletions != null) && (
                <span className={styles.mono}>
                  <span className={styles.added}>{formatChurn(pr.additions ?? 0, "added")}</span>{" "}
                  <span className={styles.removed}>
                    {formatChurn(pr.deletions ?? 0, "removed")}
                  </span>
                </span>
              )}
              {checks && (
                <span className={styles.checks}>
                  <span
                    className={
                      checks.kind === "failing"
                        ? styles.failure
                        : checks.kind === "success"
                          ? styles.success
                          : styles.pending
                    }
                  >
                    <Icon
                      name={
                        checks.kind === "failing"
                          ? "close"
                          : checks.kind === "success"
                            ? "check"
                            : "ci-running"
                      }
                      size={12}
                    />
                  </span>
                  {checks.kind === "success"
                    ? t("pr_checks_pass")
                    : checks.kind === "pending"
                      ? t("pr_checks_running")
                      : checks.count === null
                        ? t("pr_checks_failing")
                        : t("pr_checks_failing_count", { count: checks.count })}
                </span>
              )}
              {pr.is_fork === true && <span className={styles.forkTag}>{t("pr_from_fork")}</span>}
              {(pr.labels ?? []).map((label) => {
                const color = labelColor(label.color);
                return (
                  <span key={label.name} className={styles.label} title={label.name}>
                    {color && (
                      <span
                        className={styles.swatch}
                        style={{ "--label-color": color } as CSSProperties}
                        aria-hidden="true"
                      />
                    )}
                    <span className={styles.labelName}>{label.name}</span>
                  </span>
                );
              })}
            </div>
          </div>
        </div>
      </th>
      <td>
        <PullRequestPeople pr={pr} currentUser={currentUser} />
      </td>
      <td>{review && <ReviewCell review={review} />}</td>
      <td className={styles.updated}>{formatTimeAgo(pr.updated_at)}</td>
      <td>
        <PullRequestWorkspaceSlot
          repoId={repoId}
          pr={pr}
          currentUser={currentUser}
          changes={changes}
        />
        {menu && (
          <ContextMenu x={menu.x} y={menu.y} items={menuItems()} onClose={() => setMenu(null)} />
        )}
      </td>
    </tr>
  );
}

function ReviewCell({ review }: { review: ReviewSummary }) {
  const { t } = useTranslation();
  const approvals = (count: number) =>
    count === 0 ? t("pr_review_no_approvals") : t("pr_review_approvals", { count });
  const names = (people: { name: string; isYou: boolean }[]) =>
    people.map((r) => (r.isYou ? t("pr_you") : r.name)).join(", ");
  let title: string;
  let sub: string | null;
  switch (review.kind) {
    case "draft":
      title = t("pr_row_draft");
      sub = t("pr_review_not_ready");
      break;
    case "your_review":
      title = t("pr_review_yours");
      sub = approvals(review.approvals);
      break;
    case "changes_requested": {
      title = t("pr_review_changes");
      const name = review.byYou ? t("pr_you") : review.by;
      const age = review.at
        ? formatAge(review.at, (n) => t("time_ago_seconds", { n }))
        : "";
      sub = !name
        ? null
        : age
          ? t("pr_review_by_age", { name, age })
          : t("pr_review_by", { name });
      break;
    }
    case "approved":
      title = t("pr_review_approved");
      sub = review.approvals > 0 ? approvals(review.approvals) : null;
      break;
    case "waiting":
      title = t("pr_review_waiting");
      sub = t("pr_review_from", { names: names(review.from) });
      break;
    case "review_required":
      title = t("pr_review_required");
      sub =
        review.approvals > 0
          ? approvals(review.approvals)
          : review.commenters.length > 0
            ? t("pr_review_commented_by", { names: names(review.commenters) })
            : t("pr_review_nobody");
      break;
    case "commented":
      title = t("pr_review_commented");
      sub = t("pr_review_by", { name: names(review.commenters) });
      break;
    case "none":
      title = t("pr_review_none");
      sub = t("pr_review_nobody");
      break;
    case "you_reviewer":
      title = t("pr_review_you_reviewer");
      sub = null;
      break;
    case "reviewers":
      title = t("pr_review_has_reviewers");
      sub = names(review.from);
      break;
  }
  return (
    <div className={styles.review}>
      <span>{title}</span>
      {sub && <span className={styles.sub}>{sub}</span>}
    </div>
  );
}
