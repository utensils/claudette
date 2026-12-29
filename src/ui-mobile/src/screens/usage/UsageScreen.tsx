import { useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import i18n from "../../i18n";
import { Card, Chip, Meter, ModelChip, PillButton, PillRow, SectionHeader, SegmentedControl } from "../../design";
import {
  USAGE_BY_MODEL_FEATURE,
  USAGE_FEATURE,
  useCan,
  useConnectionStatus,
  useFeatureGate,
  type ParamsOf,
  type ProviderPlanLimits,
} from "../../client";
import { decodePlanLimits, decodeUsageSummary, type ShownRange, type UsageRangeKey } from "../wire";
import { ConnectionBanner } from "../../shell/ConnectionBanner";
import { Notice } from "../../shell/Notice";
import { PhaseNotice } from "../../shell/PhaseNotice";
import { useNow } from "../../shell/time";
import { screenPhase, useHostData, type HostData } from "../../shell/useHostData";
import type { ActiveConnection } from "../../types";
import styles from "./Usage.module.css";

export interface UsageScreenProps {
  machine: ActiveConnection;
  onPairAgain: () => void;
}

const money = (usd: number) => new Intl.NumberFormat(i18n.language, { style: "currency", currency: "USD" }).format(usd);
const compact = (n: number) => new Intl.NumberFormat(i18n.language, { notation: "compact", maximumFractionDigits: 1 }).format(n);
const percent = (fraction: number) => `${Math.round(fraction * 100)}%`;

const RANGES: UsageRangeKey[] = ["today", "30d"];
const PROVIDERS = ["claude", "codex", "antigravity"] as const;
type KnownProvider = (typeof PROVIDERS)[number];
const isKnown = (p: string): p is KnownProvider => (PROVIDERS as readonly string[]).includes(p);

/**
 * The Usage tab: today or the last 30 days (cost, sessions, success, tokens),
 * cost by model when the host serves it, and the plan-limit windows with
 * their reset times. Spend is the owner's: a lower role sees why, not the
 * numbers. The summary and the plan limits load separately, so a provider
 * the desktop has not read yet never hides the cost.
 */
export function UsageScreen({ machine, onPairAgain }: UsageScreenProps) {
  const { t } = useTranslation("usage");
  const { t: tShell } = useTranslation("shell");
  const id = machine.id;
  const gate = useFeatureGate(id, USAGE_FEATURE.usageSummary);
  const status = useConnectionStatus(id);
  const canView = useCan(id, USAGE_FEATURE.usageSummary, "get_usage_summary");
  const limitsOn = useFeatureGate(id, USAGE_FEATURE.planLimits) === "supported";
  const byModelOn = useFeatureGate(id, USAGE_BY_MODEL_FEATURE) === "supported";
  const [range, setRange] = useState<UsageRangeKey>("today");
  const now = useNow();

  const enabled = gate === "supported" && canView;
  const summary = useHostData(
    id,
    async (s) => {
      const decoded = decodeUsageSummary(await s.rpc.call("get_usage_summary", {} as ParamsOf<"get_usage_summary">));
      if (!decoded) throw new Error(t("unreadable"));
      return decoded;
    },
    { enabled, cache: "usage-summary" },
  );
  const limits = useHostData(
    id,
    async (s) => {
      const decoded = decodePlanLimits(await s.rpc.call("get_plan_limits", {} as ParamsOf<"get_plan_limits">));
      if (!decoded) throw new Error(t("unreadable"));
      return decoded;
    },
    { enabled: enabled && limitsOn, cache: "plan-limits" },
  );

  const phase = screenPhase({ gate, linkState: status?.state, hasData: summary.data !== null, error: summary.error });
  let body;
  if (gate === "supported" && !canView) {
    body = <Notice glyph="sleeping" title={t("owner_title")} body={t("owner_body", { name: machine.name })} />;
  } else if (phase === "content" && summary.data) {
    const data = summary.data[range];
    body = (
      <>
        {summary.error ? (
          <div role="alert" className={styles.alert}>
            <Chip variant="bad" icon="warning">
              {t("refresh_failed")}
            </Chip>
            <span>{summary.error}</span>
          </div>
        ) : null}
        <SegmentedControl label={t("range")} value={range} onChange={setRange} options={RANGES.map((r) => ({ value: r, label: t(`range_${r}`) }))} />
        {range === "today" ? <p className={styles.note}>{t("today_note", { name: machine.name })}</p> : null}
        <Kpis data={data} />
        {byModelOn ? <ByModel data={data} range={range} /> : null}
        {limitsOn ? <PlanLimits state={limits} now={now} /> : null}
      </>
    );
  } else if (phase === "auth") {
    body = null;
  } else {
    body = (
      <PhaseNotice
        phase={phase === "content" ? "loading" : phase}
        machine={machine.name}
        feature={tShell("tab_usage")}
        error={summary.error}
        onRetry={() => void summary.refresh()}
        loadingTitle={t("loading_title")}
      />
    );
  }

  return (
    <>
      <ConnectionBanner connectionId={id} name={machine.name} onPairAgain={onPairAgain} updatedAt={summary.fetchedAt} />
      {body}
    </>
  );
}

function Kpis({ data }: { data: ShownRange }) {
  const { t } = useTranslation("usage");
  const tiles: [string, string][] = [
    [t("kpi_cost"), money(data.cost_usd)],
    [t("kpi_sessions"), String(data.sessions)],
    [t("kpi_success"), data.success_rate === null ? t("none") : percent(data.success_rate)],
    [t("kpi_tokens"), compact(data.tokens)],
  ];
  return (
    <dl className={styles.kpis} aria-label={t("kpis")}>
      {tiles.map(([label, value]) => (
        <Card key={label}>
          <div className={styles.kpi}>
            <dt className={styles.kpiLabel}>{label}</dt>
            <dd className={styles.kpiValue}>{value}</dd>
          </div>
        </Card>
      ))}
    </dl>
  );
}

function ByModel({ data, range }: { data: ShownRange; range: UsageRangeKey }) {
  const { t } = useTranslation("usage");
  // A model with no cost is left out: its cost is not known (a local model, or an estimate an older host leaves out), so $0 would misstate it.
  const rows = (data.by_model ?? []).filter((r) => r.cost_usd > 0);
  const total = rows.reduce((sum, r) => sum + r.cost_usd, 0);
  return (
    <Card as="section">
      <SectionHeader title={t("by_model")} trailing={t(`range_${range}`)} />
      {rows.length === 0 ? (
        <p className={styles.note}>{t("by_model_empty")}</p>
      ) : (
        rows.map((r) => {
          const model = r.model ?? t("no_model");
          return (
            <div key={r.model ?? ""} className={styles.row}>
              <div className={styles.rowHead}>
                <ModelChip model={model} />
                <span className={styles.amount}>{money(r.cost_usd)}</span>
              </div>
              <Meter value={total > 0 ? (r.cost_usd / total) * 100 : 0} label={t("share_of_cost", { model })} />
            </div>
          );
        })
      )}
    </Card>
  );
}

function PlanLimits({ state, now }: { state: HostData<ProviderPlanLimits[]>; now: number }) {
  const { t } = useTranslation("usage");
  const { t: tShell } = useTranslation("shell");
  const providers = state.data
    ? [...PROVIDERS.flatMap((p) => state.data?.filter((x) => x.provider === p) ?? []), ...state.data.filter((x) => !isKnown(x.provider))]
    : null;
  return (
    <Card as="section">
      <SectionHeader title={t("plan_limits")} />
      {providers === null ? (
        state.error ? (
          <>
            <div role="alert" className={styles.alert}>
              <Chip variant="bad" icon="warning">
                {t("limits_failed")}
              </Chip>
              <span>{state.error}</span>
            </div>
            <PillRow>
              <PillButton label={tShell("retry")} onPress={() => void state.refresh()} />
            </PillRow>
          </>
        ) : (
          <p className={styles.note}>{tShell("loading_title")}</p>
        )
      ) : (
        providers.map((p) => <ProviderLimits key={p.provider} limits={p} now={now} />)
      )}
    </Card>
  );
}

function ProviderLimits({ limits, now }: { limits: ProviderPlanLimits; now: number }) {
  const { t } = useTranslation("usage");
  const name = isKnown(limits.provider) ? t(`provider_${limits.provider}`) : limits.provider;
  if (!limits.available || limits.windows.length === 0) {
    const reason = limits.reason === "not_signed_in" ? "reason_not_signed_in" : limits.reason === "fetch_failed" ? "reason_fetch_failed" : "reason_not_loaded";
    return (
      <div className={styles.row}>
        <h3 className={styles.provider}>{name}</h3>
        <p className={styles.note}>{limits.available ? t("no_windows") : t(reason)}</p>
      </div>
    );
  }
  return (
    <div className={styles.row}>
      <h3 className={styles.provider}>{limits.plan ? t("provider_plan", { provider: name, plan: limits.plan }) : name}</h3>
      {limits.windows.map((w) => (
        <div key={w.key} className={styles.row}>
          <div className={styles.rowHead}>
            <span>{w.label}</span>
            <span className={styles.amount}>{w.display || (w.percent_used !== null ? `${Math.round(w.percent_used)}%` : "")}</span>
          </div>
          {w.percent_used !== null ? <Meter value={w.percent_used} label={`${name} ${w.label}`} valueText={w.display || undefined} /> : null}
          {w.exhausted ? <Chip variant="bad">{t("used_up")}</Chip> : null}
          {w.resets_at_ms !== null ? <span className={styles.note}>{resetsIn(t, w.resets_at_ms, now)}</span> : null}
        </div>
      ))}
    </div>
  );
}

/** "Resets in 1h 48m", "Resets in 3d 2h", or "Reset due". */
export function resetsIn(t: TFunction<"usage">, at: number, now: number): string {
  const minutes = Math.floor((at - now) / 60_000);
  if (minutes <= 0) return t("resets_due");
  const d = Math.floor(minutes / 1440);
  const h = Math.floor((minutes % 1440) / 60);
  const m = minutes % 60;
  const when = d > 0 ? t("duration_dh", { d, h }) : h > 0 ? t("duration_hm", { h, m }) : t("duration_m", { m });
  return t("resets_in", { when });
}
