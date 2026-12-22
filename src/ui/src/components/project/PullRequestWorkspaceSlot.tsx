import type { PullRequest } from "../../types/plugin";
import { WorkspaceLinkBadge } from "./WorkspaceLinkBadge";
import type { ResolvedWorkspaceLink } from "./workspaceScmLink";

export interface PullRequestWorkspaceSlotProps {
  repoId: string;
  pr: PullRequest;
  /** The workspace already made for this PR, if there is a live one. */
  link: ResolvedWorkspaceLink | null;
}

/** The "Your workspace" cell: the user's relationship to one PR. */
export function PullRequestWorkspaceSlot({ link }: PullRequestWorkspaceSlotProps) {
  return link ? <WorkspaceLinkBadge link={link} /> : null;
}
