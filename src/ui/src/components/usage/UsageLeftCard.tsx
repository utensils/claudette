import { useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { openUsageSettings } from "../../services/tauri";
import type { AccountUsageProvider, ClaudeCodeUsage, UsageBucket } from "../../types/usage";
import { cleanClaudeAuthError, isClaudeAuthError } from "../auth/claudeAuth";
import { claudeUsageBuckets } from "./ClaudeUsageCard";
import { visibleUsageProviders } from "./usageProviders";
import {
  isUsageStale,
  oldestReadingMs,
  percentLeft,
  readingAge,
  tightestBucket,
  usageLeftBand,
} from "./usageLeft";
import { Button, Icon, LoadingLabel, Surface } from "../ui";
import { useAccountUsage, useClaudeUsage } from "./useUsageReadings";
import styles from "./UsageLeftCard.module.css";

/** What one provider has to show, whichever layout draws it. */
type CellView =
  | { kind: "reading" }
  | { kind: "message"; message: string; action?: { label: string; onClick: () => void } }
  | {
      kind: "ready";
      plan: string | null;
      fetchedAtMs: number;
      buckets: UsageBucket[];
      foot: ReactNode;
    };

/**
 * Dashboard plan usage: how much of each subscription plan is left, one
 * part per provider the user has set up. Collapsed (the default) it is
 * one row with each provider's tightest window; expanded it is the full
 * card with every window. Reads like the Usage panel does (on mount,
 * honouring the 5-minute caches, never on a timer); Refresh forces Codex
 * and Antigravity to re-read.
 */
export function UsageLeftCard() {
  const { t } = useTranslation("settings");
  const openModal = useAppStore((s) => s.openModal);
  const agentBackends = useAppStore((s) => s.agentBackends);
  const alternativeBackendsEnabled = useAppStore((s) => s.alternativeBackendsEnabled);
  const codexEnabled = useAppStore((s) => s.codexEnabled);
  const expanded = useAppStore((s) => s.dashboardUsageExpanded);
  const setExpanded = useAppStore((s) => s.setDashboardUsageExpanded);
  const [refreshToken, setRefreshToken] = useState(0);

  const providers = useMemo(
    () => visibleUsageProviders(agentBackends, alternativeBackendsEnabled, codexEnabled),
    [agentBackends, alternativeBackendsEnabled, codexEnabled],
  );

  const cells = providers.map((provider) =>
    provider === "claude" ? (
      <ClaudeCell key={provider} refreshToken={refreshToken} compact={!expanded} />
    ) : (
      <AccountCell
        key={provider}
        provider={provider}
        refreshToken={refreshToken}
        compact={!expanded}
      />
    ),
  );
  const refresh = () => setRefreshToken((n) => n + 1);
  const open = (
    <Button variant="ghost" size="sm" onClick={() => openModal("usage")}>
      {t("usage_left_open")} <Icon name="arrow-up-right" size={12} />
    </Button>
  );

  if (!expanded) {
    return (
      <Surface as="section" level={2} className={styles.strip} aria-label={t("usage_left_title")}>
        <span className={styles.stripHead}>{t("usage_left_title")}</span>
        <div className={styles.segs}>{cells}</div>
        <div className={styles.tail}>
          <StripAge providers={providers} />
          <Button
            variant="ghost"
            size="sm"
            className={styles.iconButton}
            aria-label={t("usage_panel_refresh")}
            title={t("usage_panel_refresh")}
            onClick={refresh}
          >
            <Icon name="refresh" size={14} />
          </Button>
          {open}
          <Button
            variant="ghost"
            size="sm"
            className={styles.iconButton}
            aria-expanded={false}
            aria-label={t("usage_left_expand")}
            title={t("usage_left_expand")}
            onClick={() => setExpanded(true)}
          >
            <Icon name="chevron-down" size={14} />
          </Button>
        </div>
      </Surface>
    );
  }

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
          onClick={refresh}
        >
          {t("usage_panel_refresh")}
        </Button>
        {open}
        <Button
          variant="ghost"
          size="sm"
          className={styles.iconButton}
          aria-expanded={true}
          aria-label={t("usage_left_collapse")}
          title={t("usage_left_collapse")}
          onClick={() => setExpanded(false)}
        >
          <Icon name="chevron-up" size={14} />
        </Button>
      </div>
      <div className={styles.cells}>{cells}</div>
    </Surface>
  );
}

/** One age for the whole strip: the oldest reading, amber when stale. */
function StripAge({ providers }: { providers: readonly string[] }) {
  const claudeUsage = useAppStore((s) => s.claudeCodeUsage);
  const accountUsage = useAppStore((s) => s.accountUsage);
  const fetched: number[] = [];
  for (const p of providers) {
    if (p === "claude") {
      if (claudeUsage) fetched.push(claudeUsage.fetched_at);
    } else {
      const snap = accountUsage[p as AccountUsageProvider];
      if (snap) fetched.push(snap.fetched_at_ms);
    }
  }
  const oldest = oldestReadingMs(fetched);
  if (oldest === null) return null;
  return <ReadingAgeLabel fetchedAtMs={oldest} className={styles.stripAge} />;
}

function ReadingAgeLabel({ fetchedAtMs, className }: { fetchedAtMs: number; className: string }) {
  const { t } = useTranslation("settings");
  const a = readingAge(fetchedAtMs);
  const label = a.unit === "now" ? t("usage_left_age_now") : t(`usage_left_age_${a.unit}`, { n: a.n });
  const stale = isUsageStale(fetchedAtMs);
  return <span className={`${className} ${stale ? styles.stale : ""}`}>{label}</span>;
}

function ClaudeCell({ refreshToken, compact }: { refreshToken: number; compact: boolean }) {
  const { t } = useTranslation("settings");
  const openModal = useAppStore((s) => s.openModal);
  const usage = useAppStore((s) => s.claudeCodeUsage);
  const { fetch } = useClaudeUsage(refreshToken);
  const name = t("usage_provider_claude");

  let view: CellView;
  if (!usage) {
    if (fetch.status === "loading") view = { kind: "reading" };
    else if (fetch.status === "error") {
      const signedOut = isClaudeAuthError(fetch.error);
      view = {
        kind: "message",
        message: signedOut
          ? compact
            ? t("usage_left_signed_out_short")
            : t("usage_left_claude_signed_out")
          : cleanClaudeAuthError(fetch.error),
        action: signedOut
          ? { label: t("usage_left_sign_in"), onClick: () => openModal("usage") }
          : undefined,
      };
    } else view = { kind: "message", message: t("usage_no_data") };
  } else {
    const buckets = claudeUsageBuckets(usage, {
      session: t("usage_limit_session"),
      weekAll: t("usage_limit_week_all"),
      weekSonnet: t("usage_limit_week_sonnet"),
      weekOpus: t("usage_limit_week_opus"),
      pctUsed: (pct) => t("usage_pct_used", { pct }),
    });
    view =
      buckets.length === 0
        ? { kind: "message", message: t("usage_no_data") }
        : {
            kind: "ready",
            plan: usage.subscription_type,
            fetchedAtMs: usage.fetched_at,
            buckets,
            foot: usage.usage.extra_usage ? <ClaudeExtraFoot usage={usage} /> : null,
          };
  }
  return <Cell name={name} view={view} compact={compact} />;
}

function ClaudeExtraFoot({ usage }: { usage: ClaudeCodeUsage }) {
  const { t } = useTranslation("settings");
  const extra = usage.usage.extra_usage;
  if (!extra) return null;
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
  return (
    <>
      <span>{t("usage_extra_title")}</span>
      <span className={styles.footValue}>{value}</span>
      <button
        type="button"
        className={styles.footLink}
        onClick={() => void openUsageSettings().catch(() => {})}
      >
        {extra.is_enabled ? t("usage_extra_manage") : t("usage_extra_enable")}
      </button>
    </>
  );
}

function AccountCell({
  provider,
  refreshToken,
  compact,
}: {
  provider: AccountUsageProvider;
  refreshToken: number;
  compact: boolean;
}) {
  const { t } = useTranslation("settings");
  const state = useAccountUsage(provider, refreshToken);
  const name = t(`usage_provider_${provider}`);

  let view: CellView;
  if (state.status === "loading") view = { kind: "reading" };
  else if (state.status === "error") view = { kind: "message", message: state.error };
  else if (!state.snapshot || state.snapshot.buckets.length === 0)
    view = { kind: "message", message: t(`usage_${provider}_unavailable`) };
  else {
    const snapshot = state.snapshot;
    view = {
      kind: "ready",
      plan: snapshot.source_label !== name ? snapshot.source_label : null,
      fetchedAtMs: snapshot.fetched_at_ms,
      buckets: snapshot.buckets,
      foot: snapshot.note ? <span>{snapshot.note}</span> : null,
    };
  }
  return <Cell name={name} view={view} compact={compact} />;
}

function Cell({ name, view, compact }: { name: string; view: CellView; compact: boolean }) {
  if (compact) return <Segment name={name} view={view} />;
  switch (view.kind) {
    case "reading":
      return <ReadingCell name={name} />;
    case "message":
      return (
        <MessageCell
          name={name}
          message={view.message}
          action={
            view.action ? (
              <Button variant="secondary" size="sm" onClick={view.action.onClick}>
                {view.action.label}
              </Button>
            ) : null
          }
        />
      );
    case "ready":
      return (
        <ReadyCell
          name={name}
          plan={view.plan}
          fetchedAtMs={view.fetchedAtMs}
          buckets={view.buckets}
          foot={view.foot}
        />
      );
  }
}

/** Collapsed: one provider's tightest window in a single line. */
function Segment({ name, view }: { name: string; view: CellView }) {
  const { t } = useTranslation("settings");
  const openModal = useAppStore((s) => s.openModal);

  if (view.kind === "reading") {
    return (
      <div className={styles.seg}>
        <span className={styles.segName}>{name}</span>
        <span className={styles.segMsg}>
          <LoadingLabel label={t("usage_left_reading", { name })} />
        </span>
      </div>
    );
  }
  if (view.kind === "message") {
    return (
      <div className={styles.seg} title={view.message}>
        <span className={styles.segName}>{name}</span>
        <span className={styles.segMsg}>{view.message}</span>
        {view.action && (
          <button type="button" className={styles.segLink} onClick={view.action.onClick}>
            {view.action.label}
          </button>
        )}
      </div>
    );
  }

  const head = tightestBucket(view.buckets);
  if (!head) {
    return (
      <div className={styles.seg}>
        <span className={styles.segName}>{name}</span>
        <span className={styles.segMsg}>{t("usage_left_no_limit")}</span>
      </div>
    );
  }
  const left = percentLeft(head);
  const band = usageLeftBand(left);
  const stale = isUsageStale(view.fetchedAtMs);
  const caption = head.secondary_text ? `${head.label} · ${head.secondary_text}` : head.label;
  const summary = [
    t("usage_left_tooltip_line", { name, pct: left, label: head.label }),
    ...view.buckets
      .filter((b) => b !== head)
      .map((b) =>
        b.is_bounded
          ? t("usage_left_window_line", { label: b.label, pct: percentLeft(b) })
          : t("usage_left_window_no_limit", { label: b.label }),
      ),
  ].join("\n");

  return (
    <button
      type="button"
      className={`${styles.seg} ${styles.segButton} ${stale ? styles.isStale : ""}`}
      aria-label={summary}
      onClick={() => openModal("usage")}
    >
      <span className={styles.segName}>{name}</span>
      <span className={`${styles.segPct} ${styles[band] ?? ""}`}>
        {left}%<span className={styles.segLeft}>{t("usage_left_word")}</span>
      </span>
      <span className={styles.segTrack} aria-hidden="true">
        <span className={`${styles.segFill} ${styles[band] ?? ""}`} style={{ width: `${left}%` }} />
      </span>
      <span className={styles.segWin}>{caption}</span>
      <span className={styles.pop} aria-hidden="true">
        {view.buckets.map((b) => {
          const bl = b.is_bounded ? percentLeft(b) : null;
          return (
            <span key={b.key} className={styles.popRow}>
              <span>{b.label}</span>
              <span className={`${styles.popFig} ${bl === null ? "" : (styles[usageLeftBand(bl)] ?? "")}`}>
                {bl === null ? t("usage_left_no_limit") : `${bl}%`}
              </span>
              {b.secondary_text && <span className={styles.popReset}>{b.secondary_text}</span>}
            </span>
          );
        })}
      </span>
    </button>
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
  return (
    <div className={styles.top}>
      <span className={styles.name}>{name}</span>
      {plan && <span className={styles.plan}>{plan}</span>}
      {fetchedAtMs !== undefined && fetchedAtMs > 0 && (
        <ReadingAgeLabel fetchedAtMs={fetchedAtMs} className={styles.age} />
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
