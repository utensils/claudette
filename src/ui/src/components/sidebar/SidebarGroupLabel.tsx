import { useTranslation } from "react-i18next";
import type { SidebarGroup } from "../../utils/sidebarView";

/** The heading of a PR-state or agent-state group in the sidebar. Agent
 *  groups reuse the dashboard's status chip names. */
export function SidebarGroupLabel({ group }: { group: SidebarGroup }) {
  const { t } = useTranslation("sidebar");
  const { t: td } = useTranslation("dashboard");
  if (group.kind === "agent") {
    switch (group.id) {
      case "needs-you": return <>{td("filter_needs_you")}</>;
      case "running": return <>{td("filter_running")}</>;
      case "review": return <>{td("filter_review")}</>;
      case "failed": return <>{td("filter_failed")}</>;
      case "idle": return <>{td("filter_idle")}</>;
      case "archived": return <>{t("status_archived")}</>;
    }
  }
  switch (group.id) {
    case "merged": return <>{t("status_merged")}</>;
    case "in-review": return <>{t("status_in_review")}</>;
    case "draft": return <>{t("status_draft")}</>;
    case "in-progress": return <>{t("status_in_progress")}</>;
    case "closed": return <>{t("status_closed")}</>;
    case "archived": return <>{t("status_archived")}</>;
    default: return <>{group.id}</>;
  }
}
