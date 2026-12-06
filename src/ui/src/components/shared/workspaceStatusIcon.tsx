import type { ComponentType, CSSProperties } from "react";
import i18n from "../../i18n";
import type { ScmSummary } from "../../types/plugin";
import { Icon, type IconName, type IconSize } from "../ui";

type PrGlyphProps = { size?: IconSize; className?: string; style?: CSSProperties };

const glyph = (name: IconName): ComponentType<PrGlyphProps> =>
  function PrGlyph(props) {
    return <Icon name={name} {...props} />;
  };

const MergeGlyph = glyph("merge");
const ClosedGlyph = glyph("pr-closed");
const DraftGlyph = glyph("pr-draft");
const OpenGlyph = glyph("pull-request");

/**
 * Visual spec for the PR-state status icon shown on a workspace row /
 * card. Shared between the Sidebar workspace list and the Dashboard
 * "Active Workspaces" cards so the two surfaces never diverge on what a
 * merged / open / draft / closed PR looks like.
 *
 * Callers are responsible for the wrapper element + className (each
 * surface owns its own CSS-module styling for the icon slot).
 */
export interface ScmPrIconSpec {
  /** Glyph name, for callers that render their own `<Icon>`. */
  iconName: IconName;
  /** Ready-to-render glyph component for `<spec.Icon size={14} />`. */
  Icon: ComponentType<PrGlyphProps>;
  color: string;
  /** Default English title; surfaces with i18n can override via the
   *  returned PR / CI state if they need a localized tooltip. */
  title: string;
  prState: NonNullable<ScmSummary["prState"]>;
  ciState: ScmSummary["ciState"];
}

/**
 * Resolve the PR-state icon for a workspace from its cached SCM summary.
 * Returns `null` when the workspace has no associated PR — callers
 * should fall through to their existing "stopped / idle" rendering.
 *
 * Precedence within PR state:
 *   merged → merge (badge-plan)
 *   closed → pr-closed (status-stopped)
 *   draft  → pr-draft (text-dim)
 *   open   → pull-request tinted by CI state
 *            (failure→stopped, pending→ask, otherwise→done)
 */
export function resolveScmPrIcon(
  summary: ScmSummary | undefined,
): ScmPrIconSpec | null {
  if (!summary?.hasPr || !summary.prState) return null;
  const { prState, ciState } = summary;
  const iconName: IconName =
    prState === "merged" ? "merge"
      : prState === "closed" ? "pr-closed"
        : prState === "draft" ? "pr-draft"
          : "pull-request";
  const Glyph =
    prState === "merged" ? MergeGlyph
      : prState === "closed" ? ClosedGlyph
        : prState === "draft" ? DraftGlyph
          : OpenGlyph;
  const color =
    prState === "merged" ? "var(--badge-plan)"
      : prState === "closed" ? "var(--status-stopped)"
        : prState === "draft" ? "var(--text-dim)"
          : ciState === "failure" ? "var(--status-stopped)"
            : ciState === "pending" ? "var(--badge-ask)"
              : "var(--badge-done)";
  // Fall back to the raw state if a plugin ever reports one outside the
  // typed union, rather than showing an i18n key.
  const prStateLabel = i18n.t(`pr_state_${prState}`, { defaultValue: prState });
  return {
    iconName,
    Icon: Glyph,
    color,
    title: ciState
      ? i18n.t("pr_status_title_ci", {
          state: prStateLabel,
          ci: i18n.t(`ci_state_${ciState}`, { defaultValue: ciState }),
        })
      : i18n.t("pr_status_title", { state: prStateLabel }),
    prState,
    ciState,
  };
}
