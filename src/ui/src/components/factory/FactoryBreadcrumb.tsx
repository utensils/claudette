import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import type { Factory, FactoryTask } from "../../types/factory";
import styles from "./FactoryView.module.css";

/** One line above a worker's chat: `<factory> › <task>`; the factory name opens its board. */
export function FactoryBreadcrumb({ factory, task }: { factory: Factory; task: FactoryTask }) {
  const { t } = useTranslation("factory");
  const openBoard = () => {
    const s = useAppStore.getState();
    s.setFactoryViewTab(factory.id, "board");
    s.selectWorkspace(factory.lead_workspace_id);
  };
  return (
    <nav className={styles.breadcrumb} aria-label={t("breadcrumb.aria")}>
      <button
        type="button"
        className={styles.breadcrumbLink}
        onClick={openBoard}
        title={t("breadcrumb.open_board", { name: factory.name })}
      >
        {factory.name}
      </button>
      <span aria-hidden="true">›</span>
      <span className={styles.breadcrumbTask} title={task.title} aria-current="page">
        {task.title}
      </span>
    </nav>
  );
}
