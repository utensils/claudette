import { useMemo } from "react";
import { useAppStore } from "../stores/useAppStore";
import {
  isScmLinkShown,
  resolveWorkspaceLink,
  type ResolvedWorkspaceLink,
} from "../components/project/workspaceScmLink";

/// Resolve the workspace (if any) currently working on a given issue/PR,
/// for the project-view "in progress" badge and the right-click "Go to
/// workspace" menu item.
///
/// Returns `null` when no workspace is linked, or when the linked
/// workspace has been archived / hard-deleted — see `resolveWorkspaceLink`
/// for the "keep row, hide badge" rationale (issue #898).
///
/// Also returns `null` for issue links while `projectViewIssuesPrsEnabled`
/// is off: they belong to the optional Issues list, so toggling it off hides
/// their badges live. PR links always show.
export function useWorkspaceScmLink(
  repoId: string,
  kind: "issue" | "pr",
  number: number,
): ResolvedWorkspaceLink | null {
  const enabled = useAppStore((s) => s.projectViewIssuesPrsEnabled);
  const links = useAppStore((s) => s.workspaceScmLinks);
  const workspaces = useAppStore((s) => s.workspaces);
  return useMemo(
    () =>
      isScmLinkShown(kind, enabled)
        ? resolveWorkspaceLink(links, workspaces, { repoId, kind, number })
        : null,
    [enabled, links, workspaces, repoId, kind, number],
  );
}
