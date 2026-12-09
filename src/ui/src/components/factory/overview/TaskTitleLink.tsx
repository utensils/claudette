import { useAppStore } from "../../../stores/useAppStore";
import styles from "./FactoryOverview.module.css";

/** A task's title that opens its drawer on the Board. Plain text when the task is unknown. */
export function TaskTitleLink({
  factoryId,
  taskId,
  className,
  children,
}: {
  factoryId: string;
  taskId: string | null | undefined;
  className?: string;
  children: React.ReactNode;
}) {
  if (!taskId) return <span className={className}>{children}</span>;
  return (
    <button
      type="button"
      className={`${styles.titleLink} ${className ?? ""}`}
      data-open-task={taskId}
      onClick={() => useAppStore.getState().openFactoryTask(factoryId, taskId)}
    >
      {children}
    </button>
  );
}
