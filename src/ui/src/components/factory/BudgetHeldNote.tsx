import { useTranslation } from "react-i18next";
import type { FactoryStatusSnapshot } from "../../types/factory";
import { formatUsd } from "./factoryModel";
import styles from "./FactoryView.module.css";

/** The command that raises a factory's budget; there is no in-app editor. */
export function budgetCommand(factoryId: string): string {
  return `claudette factory settings ${factoryId} --budget <USD>`;
}

interface BudgetHeldNoteProps {
  snapshot: FactoryStatusSnapshot | undefined;
  /** Which translated sentence to use: the header's or the owner panel's. */
  where: "header" | "owner";
}

/**
 * Says that spend reached the budget, so no run starts and the lead is no
 * longer woken, with the command that raises the budget. Renders nothing
 * unless the backend reports the hold (`budget_wakes_held`).
 */
export function BudgetHeldNote({ snapshot, where }: BudgetHeldNoteProps) {
  const { t, i18n } = useTranslation("factory");
  if (!snapshot?.budget_wakes_held) return null;
  const { spent_usd, budget_usd } = snapshot.spend;
  return (
    <p className={styles.blockedNote} role="status" data-testid={`budget-held-${where}`}>
      {t(`${where}.budget_held`, {
        spent: formatUsd(spent_usd, i18n.language),
        budget: formatUsd(budget_usd ?? spent_usd, i18n.language),
      })}{" "}
      <code className={styles.budgetCommand}>{budgetCommand(snapshot.factory_id)}</code>{" "}
      {t("header.budget_held_clear")} <code className={styles.budgetCommand}>--clear-budget</code>
    </p>
  );
}
