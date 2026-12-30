import { useTranslation } from "react-i18next";
import { localMidnight, useConnectionStatus, type PortfolioRow } from "../../client";
import { Card, Chip, PillButton, PillRow, SectionHeader } from "../../design";
import { ConnectionBanner } from "../../shell/ConnectionBanner";
import { Notice } from "../../shell/Notice";
import { PhaseNotice } from "../../shell/PhaseNotice";
import { screenPhase, useHostData } from "../../shell/useHostData";
import type { ActiveConnection } from "../../types";
import { useFactoryUpdates } from "./useFactoryUpdates";
import { money } from "./format";
import styles from "./Factories.module.css";

export interface FactoryListProps {
  machine: ActiveConnection;
  onPairAgain: () => void;
  onOpen: (factoryId: string) => void;
}

const HEALTH_CHIPS = {
  budget: "warn",
  stalled: "warn",
  capacity: "warn",
  never_started: "neutral",
} as const;
type ShownHealth = keyof typeof HEALTH_CHIPS;
const isShownHealth = (kind: string): kind is ShownHealth => kind in HEALTH_CHIPS;

/** The factories on the machine: name, health, progress, spend and how many need the owner. */
export function FactoryList({ machine, onPairAgain, onOpen }: FactoryListProps) {
  const { t } = useTranslation("factories");
  const { t: tShell } = useTranslation("shell");
  const id = machine.id;
  const status = useConnectionStatus(id);
  const connected = status?.state === "connected";
  const data = useHostData(id, (s) => s.rpc.call("factory_portfolio", { since: localMidnight() }), { cache: "factories" });
  useFactoryUpdates(id, () => {
    if (connected) void data.refresh();
  });

  const phase = screenPhase({ gate: "supported", linkState: status?.state, hasData: data.data !== null, error: data.error });
  let body;
  if (phase === "content" && data.data) {
    const { rows, needs_you_total: waiting } = data.data;
    body =
      rows.length === 0 ? (
        <Notice glyph="idle" title={t("empty_title")} body={t("empty_body", { name: machine.name })} />
      ) : (
        <>
          {data.error ? <RefreshFailed message={data.error} onRetry={() => void data.refresh()} /> : null}
          <SectionHeader title={t("factories")} trailing={waiting > 0 ? t("waiting_total", { count: waiting }) : undefined} />
          <ul className={styles.rows} aria-label={t("factories")}>
            {rows.map((row) => (
              <li key={row.factory_id}>
                <FactoryRow row={row} onOpen={() => onOpen(row.factory_id)} />
              </li>
            ))}
          </ul>
        </>
      );
  } else if (phase === "auth") {
    body = null;
  } else {
    body = (
      <PhaseNotice
        phase={phase === "content" ? "loading" : phase}
        machine={machine.name}
        feature={tShell("tab_factories")}
        error={data.error}
        onRetry={() => void data.refresh()}
        loadingTitle={t("loading_title")}
      />
    );
  }
  return (
    <>
      <ConnectionBanner connectionId={id} name={machine.name} onPairAgain={onPairAgain} updatedAt={data.fetchedAt} />
      {body}
    </>
  );
}

export function RefreshFailed({ message, onRetry }: { message: string; onRetry: () => void }) {
  const { t } = useTranslation("factories");
  const { t: tShell } = useTranslation("shell");
  return (
    <div role="alert" className={styles.feedback}>
      <Chip variant="bad" icon="warning">
        {t("refresh_failed")}
      </Chip>
      <span className={styles.meta}>{message}</span>
      <PillRow>
        <PillButton variant="ghost" label={tShell("retry")} onPress={onRetry} />
      </PillRow>
    </div>
  );
}

function FactoryRow({ row, onOpen }: { row: PortfolioRow; onOpen: () => void }) {
  const { t } = useTranslation("factories");
  const health = row.health?.kind ?? "";
  const spend = row.budget_usd === null ? t("spend_no_budget", { spent: money(row.spent_usd) }) : t("spend_of_budget", { spent: money(row.spent_usd), budget: money(row.budget_usd) });
  return (
    <Card>
      <button type="button" className={styles.rowButton} aria-label={t("open_factory", { name: row.name })} onClick={onOpen}>
        <span className={styles.rowName}>{row.name}</span>
        <span className={styles.chips}>
          {row.needs_you > 0 ? <Chip variant="ask">{t("need_you_count", { count: row.needs_you })}</Chip> : null}
          {row.status === "paused" ? <Chip variant="warn">{t("status_paused")}</Chip> : null}
          {isShownHealth(health) ? <Chip variant={HEALTH_CHIPS[health]}>{t(`health_${health}`)}</Chip> : null}
        </span>
        <span className={styles.meta}>{t("progress", { done: row.done, total: row.total })}</span>
        <span className={styles.meta}>{spend}</span>
      </button>
    </Card>
  );
}
