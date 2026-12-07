import { useTranslation } from "react-i18next";
import { AgentStatus } from "../ui";
import rowStyles from "./WorkspaceRow.module.css";

/**
 * Status-slot glyph for a sleeping workspace row: the `sleeping`
 * AgentStatus crescent, the same 3×3 pixel family as every other state,
 * so the slot never mixes chrome icons with agent glyphs.
 */
export function WorkspaceSleepIcon() {
  const { t } = useTranslation("sidebar");
  const label = t("workspace_sleeping");
  return (
    <span className={rowStyles.glyph} title={label}>
      <AgentStatus state="sleeping" label={label} />
    </span>
  );
}
