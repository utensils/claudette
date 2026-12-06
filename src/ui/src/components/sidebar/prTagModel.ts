import type { IconName } from "../ui";
import type { ScmSummary } from "../../types/plugin";
import { resolveScmPrIcon } from "../shared/workspaceStatusIcon";

/** What a workspace's PR tag shows: the glyph whose shape carries the PR
 *  state, whether a failing check turns it red, and its tooltip. */
export interface PrTagSpec {
  glyph: IconName;
  /** Only a failing check on a PR still in review (open or draft) is red;
   *  merged and closed PRs stay neutral whatever their CI said. */
  failing: boolean;
  /** Tooltip and accessible name, e.g. "PR: open, CI: pending". */
  title: string;
}

/**
 * Resolve the neutral PR tag for a workspace row or card from its cached
 * SCM summary. Returns `null` when the workspace has no PR.
 *
 * Glyph and tooltip come from the shared `resolveScmPrIcon`; the tag
 * drops its status colours. Shape alone says open / draft / merged /
 * closed, and the tooltip names the PR and CI state (pending vs passing
 * lives there, not in colour).
 */
export function resolvePrTag(summary: ScmSummary | undefined): PrTagSpec | null {
  const spec = resolveScmPrIcon(summary);
  if (!spec) return null;
  const inReview = spec.prState === "open" || spec.prState === "draft";
  return {
    glyph: spec.iconName,
    failing: inReview && spec.ciState === "failure",
    title: spec.title,
  };
}
