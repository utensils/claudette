import { useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { openUsageSettings } from "../../services/tauri";
import type { AccountUsageProvider, UsageBucket } from "../../types/usage";
import { cleanClaudeAuthError, isClaudeAuthError } from "../auth/claudeAuth";
import { claudeUsageBuckets } from "./ClaudeUsageCard";
import { visibleUsageProviders } from "./usageProviders";
import {
  isUsageStale,
  percentLeft,
  readingAge,
  tightestBucket,
  usageLeftBand,
} from "./usageLeft";
import { Button, Icon, LoadingLabel, Surface } from "../ui";
import { useAccountUsage, useClaudeUsage } from "./useUsageReadings";
import styles from "./UsageLeftCard.module.css";

/**
 * Dashboard card: how much of each subscription plan is left, one cell
 * per provider the user has set up. Reads like the Usage panel does (on
 * mount, honouring the 5-minute caches, never on a timer); Refresh forces
 * Codex and Antigravity to re-read.
 */
export function UsageLeftCard() {
  const { t } = useTranslation("settings");
  const openModal = useAppStore((s) => s.openModal);
  const agentBackends = useAppStore((s) => s.agentBackends);
  const alternativeBackendsEnabled = useAppStore((s) => s.alternativeBackendsEnabled);
  const codexEnabled = useAppStore((s) => s.codexEnabled);
  const [refreshToken, setRefreshToken] = useState(0);

  const providers = useMemo(
    () => visibleUsageProviders(agentBackends, alternativeBackendsEnabled, codexEnabled),
    [agentBackends, alternativeBackendsEnabled, codexEnabled],
  );

  return (
    <Surface as="section" level={2} className={styles.card} aria-labelledby="usage-left-title">
      <div className={styles.header}>
        <h2 id="usage-left-title" className={styles.title}>
          {t("usage_left_title")}
        </h2>
        <span className={styles.hint}>{t("usage_left_hint")}</span>
        <Button
          variant="secondary"
          size="sm"
          className={styles.refresh}
          icon={<Icon name="refresh" size={14} />}
          onClick={() => setRefreshToken((n) => n + 1)}
        >
          {t("usage_panel_refresh")}
        </Button>
        <Button variant="ghost" size="sm" onClick={() => openModal("usage")}>
          {t("usage_left_open")} <Icon name="arrow-up-right" size={12} />
        </Button>
      </div>
      <div className={styles.cells}>
        {providers.map((provider) =>
          provider === "claude" ? (
            <ClaudeCell key={provider} refreshToken={refreshToken} />
          ) : (
            <AccountCell key={provider} provider={provider} refreshToken={refreshToken} />
          ),
        )}
      </div>
    </Surface>
  );
}

function ClaudeCell({ refreshToken }: { refreshToken: number }) {
  const { t } = useTranslation("settings");
  const openModal = useAppStore((s) => s.openModal);
  const usage = useAppStore((s) => s.claudeCodeUsage);
  const { fetch } = useClaudeUsage(refreshToken);
  const name = t("usage_provider_claude");

  if (!usage) {
    if (fetch.status === "loading") return <ReadingCell name={name} />;
    if (fetch.status === "error") {
      const signedOut = isClaudeAuthError(fetch.error);
      return (
        <MessageCell
          name={name}
          message={signedOut ? t("usage_left_claude_signed_out") : cleanClaudeAuthError(fetch.error)}
          action={
            signedOut ? (
              <Button variant="secondary" size="sm" onClick={() => openModal("usage")}>
                {t("usage_left_sign_in")}
              </Button>
            ) : null
          }
        />
      );
    }
    return <MessageCell name={name} message={t("usage_no_data")} />;
  }

  const buckets = claudeUsageBuckets(usage, {
    session: t("usage_limit_session"),
    weekAll: t("usage_limit_week_all"),
    weekSonnet: t("usage_limit_week_sonnet"),
    weekOpus: t("usage_limit_week_opus"),
    pctUsed: (pct) => t("usage_pct_used", { pct }),
  });
  if (buckets.length === 0) return <MessageCell name={name} message={t("usage_no_data")} />;

  const extra = usage.usage.extra_usage;
  const openManage = () => void openUsageSettings().catch(() => {});
  let foot: ReactNode = null;
  if (extra) {
    const hasLimit = extra.monthly_limit !== null && extra.monthly_limit !== undefined;
    const used = `$${((extra.used_credits ?? 0) / 100).toFixed(2)}`;
    const value = !extra.is_enabled
      ? t("usage_left_extra_off")
      : hasLimit
        ? t("usage_left_extra_of", {
            used,
            limit: `$${((extra.monthly_limit as number) / 100).toFixed(2)}`,
          })
        : used;
    foot = (
      <>
        <span>{t("usage_extra_title")}</span>
        <span className={styles.footValue}>{value}</span>
        <button type="button" className={styles.footLink} onClick={openManage}>
          {extra.is_enabled ? t("usage_extra_manage") : t("usage_extra_enable")}
        </button>
      </>
    );
  }

  return (
    <ReadyCell
      name={name}
      plan={usage.subscription_type}
      fetchedAtMs={usage.fetched_at}
      buckets={buckets}
      foot={foot}
    />
  );
}

function AccountCell({
  provider,
  refreshToken,
}: {
  provider: AccountUsageProvider;
  refreshToken: number;
}) {
  const { t } = useTranslation("settings");
  const state = useAccountUsage(provider, refreshToken);
  const name = t(`usage_provider_${provider}`);

  if (state.status === "loading") return <ReadingCell name={name} />;
  if (state.status === "error") return <MessageCell name={name} message={state.error} />;
  const snapshot = state.snapshot;
  if (!snapshot || snapshot.buckets.length === 0) {
    return <MessageCell name={name} message={t(`usage_${provider}_unavailable`)} />;
  }
  return (
    <ReadyCell
      name={name}
      plan={snapshot.source_label !== name ? snapshot.source_label : null}
      fetchedAtMs={snapshot.fetched_at_ms}
      buckets={snapshot.buckets}
      foot={snapshot.note ? <span>{snapshot.note}</span> : null}
    />
  );
}

function CellTop({
  name,
  plan,
  fetchedAtMs,
}: {
  name: string;
  plan?: string | null;
  fetchedAtMs?: number;
}) {
  const { t } = useTranslation("settings");
  let age: string | null = null;
  if (fetchedAtMs && fetchedAtMs > 0) {
    const a = readingAge(fetchedAtMs);
    age = a.unit === "now" ? t("usage_left_age_now") : t(`usage_left_age_${a.unit}`, { n: a.n });
  }
  const stale = fetchedAtMs ? isUsageStale(fetchedAtMs) : false;
  return (
    <div className={styles.top}>
      <span className={styles.name}>{name}</span>
      {plan && <span className={styles.plan}>{plan}</span>}
      {age && (
        <span className={`${styles.age} ${stale ? styles.stale : ""}`}>{age}</span>
      )}
    </div>
  );
}

function ReadyCell({
  name,
  plan,
  fetchedAtMs,
  buckets,
  foot,
}: {
  name: string;
  plan: string | null;
  fetchedAtMs: number;
  buckets: UsageBucket[];
  foot: ReactNode;
}) {
  const { t } = useTranslation("settings");
  const stale = isUsageStale(fetchedAtMs);
  const head = tightestBucket(buckets);
  const headLeft = head ? percentLeft(head) : null;

  return (
    <div className={`${styles.cell} ${stale ? styles.isStale : ""}`}>
      <CellTop name={name} plan={plan} fetchedAtMs={fetchedAtMs} />
      {head && headLeft !== null ? (
        <>
          <div className={styles.big}>
            <span className={`${styles.num} ${styles[usageLeftBand(headLeft)] ?? ""}`}>
              {headLeft}%
            </span>
            <span className={styles.left}>{t("usage_left_word")}</span>
          </div>
          <div className={styles.sub}>
            {head.secondary_text ? `${head.label} · ${head.secondary_text}` : head.label}
          </div>
        </>
      ) : (
        <div className={styles.big}>
          <span className={`${styles.num} ${styles.none}`}>{t("usage_left_no_limit")}</span>
        </div>
      )}
      <ul className={styles.list}>
        {buckets.map((b) => (
          <WindowRow key={b.key} bucket={b} />
        ))}
      </ul>
      {foot && <div className={styles.foot}>{foot}</div>}
    </div>
  );
}

function WindowRow({ bucket }: { bucket: UsageBucket }) {
  const { t } = useTranslation("settings");
  const left = bucket.is_bounded ? percentLeft(bucket) : null;
  const band = left === null ? "none" : usageLeftBand(left);
  return (
    <li className={styles.window}>
      <div className={styles.windowHead}>
        <span>{bucket.label}</span>
        <span className={`${styles.fig} ${styles[band] ?? ""}`}>
          {left === null ? t("usage_left_no_limit") : `${left}%`}
        </span>
      </div>
      <div className={styles.track}>
        <div
          className={`${styles.fill} ${styles[band] ?? ""}`}
          style={{ width: `${left === null ? 100 : left}%` }}
        />
      </div>
      {bucket.secondary_text && <span className={styles.reset}>{bucket.secondary_text}</span>}
    </li>
  );
}

function ReadingCell({ name }: { name: string }) {
  const { t } = useTranslation("settings");
  return (
    <div className={styles.cell}>
      <CellTop name={name} />
      <div className={styles.message}>
        <LoadingLabel label={t("usage_left_reading", { name })} />
      </div>
      <div className={styles.ghost} aria-hidden="true">
        <i />
        <i />
        <i />
      </div>
    </div>
  );
}

function MessageCell({
  name,
  message,
  action = null,
}: {
  name: string;
  message: string;
  action?: ReactNode;
}) {
  return (
    <div className={styles.cell}>
      <CellTop name={name} />
      <div className={styles.off}>
        <span>{message}</span>
        {action}
      </div>
    </div>
  );
}
