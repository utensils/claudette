import { useTranslation } from "react-i18next";
import { Icon, type IconName } from "../ui";
import type { PullRequest } from "../../types/plugin";
import { pullRequestPeople, type Person, type PersonState } from "./pullRequestModel";
import styles from "./PullRequests.module.css";

/** Badges shown beside the author before the rest fold into "+N". */
const SHOWN = 4;

const NAME_KEY = {
  author: "pr_person_author",
  assigned: "pr_person_assigned",
  reviewer: "pr_person_reviewer",
  requested: "pr_person_requested",
  approved: "pr_person_approved",
  changes_requested: "pr_person_changes_requested",
  commented: "pr_person_commented",
  dismissed: "pr_person_dismissed",
  reviewed: "pr_person_reviewed",
} as const satisfies Record<PersonState, string>;

const BADGE: Partial<Record<PersonState, { icon: IconName; className: string }>> = {
  approved: { icon: "check", className: styles.success },
  changes_requested: { icon: "close", className: styles.failure },
  requested: { icon: "clock", className: styles.pending },
  commented: { icon: "chat", className: styles.neutral },
};

export function PullRequestPeople({
  pr,
  currentUser,
}: {
  pr: PullRequest;
  currentUser: string | null | undefined;
}) {
  const { t } = useTranslation();
  const { author, others } = pullRequestPeople(pr, currentUser);
  const describe = (p: Person) =>
    t(NAME_KEY[p.state], { name: p.isYou ? t("pr_you") : p.name });
  const hidden = others.slice(SHOWN);

  const avatar = (p: Person) => {
    const badge = BADGE[p.state];
    const label = describe(p);
    return (
      <span
        key={p.key}
        className={`${styles.avatar}${p.isYou ? ` ${styles.avatarYou}` : ""}`}
        role="img"
        aria-label={label}
        title={label}
      >
        {p.isYou ? t("pr_you") : p.name.slice(0, 2).toUpperCase()}
        {badge && (
          <span className={`${styles.avatarBadge} ${badge.className}`}>
            <Icon name={badge.icon} size={12} />
          </span>
        )}
      </span>
    );
  };

  return (
    <div className={styles.people}>
      {author && avatar(author)}
      {author && others.length > 0 && <span className={styles.separator} aria-hidden="true" />}
      {others.slice(0, SHOWN).map(avatar)}
      {hidden.length > 0 && (
        <span
          className={styles.morePeople}
          role="img"
          aria-label={hidden.map(describe).join("; ")}
          title={hidden.map(describe).join("; ")}
        >
          +{hidden.length}
        </span>
      )}
    </div>
  );
}
