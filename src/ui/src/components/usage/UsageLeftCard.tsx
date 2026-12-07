import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import type { AccountUsageProvider, UsageBucket } from "../../types/usage";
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

/** What one provider has to show. */
type SegmentView =
  | { kind: "reading" }
  | { kind: "message"; message: string; action?: { label: string; onClick: () => void } }
  | { kind: "ready"; fetchedAtMs: number; buckets: UsageBucket[] };

/**
 * Dashboard plan usage: one row with each set-up provider's tightest
 * window. Every window, extra usage and credits live in the Usage panel
 * (Open usage). Reads like the panel does (on mount, honouring the
 * 5-minute caches, never on a timer); Refresh forces Codex and
 * Antigravity to re-read.
 */
export function UsageLeftCard() {
  const { t } = useTranslation("settings");
  const openModal = useAppStore((s) => s.openModal);
  const agentBackends = useAppStore((s) => s.agentBackends);
  const codexEnabled = useAppStore((s) => s.codexEnabled);
  const antigravityEnabled = useAppStore((s) => s.antigravityEnabled);
  const [refreshToken, setRefreshToken] = useState(0);

  const providers = useMemo(
    () => visibleUsageProviders(agentBackends, codexEnabled, antigravityEnabled),
    [agentBackends, codexEnabled, antigravityEnabled],
  );

  return (
    <Surface as="section" level={2} className={styles.strip} aria-label={t("usage_left_title")}>
      <span className={styles.stripHead}>{t("usage_left_title")}</span>
      <div className={styles.segs}>
        {providers.map((provider) =>
          provider === "claude" ? (
            <ClaudeSegment key={provider} refreshToken={refreshToken} />
          ) : (
            <AccountSegment key={provider} provider={provider} refreshToken={refreshToken} />
          ),
        )}
      </div>
      <div className={styles.tail}>
        <StripAge providers={providers} />
        <Button
          variant="ghost"
          size="sm"
          className={styles.iconButton}
          aria-label={t("usage_panel_refresh")}
          title={t("usage_panel_refresh")}
          onClick={() => setRefreshToken((n) => n + 1)}
        >
          <Icon name="refresh" size={14} />
        </Button>
        <Button variant="ghost" size="sm" onClick={() => openModal("usage")}>
          {t("usage_left_open")} <Icon name="arrow-up-right" size={12} />
        </Button>
      </div>
    </Surface>
  );
}

/** One age for the whole strip: the oldest reading, amber when stale. */
function StripAge({ providers }: { providers: readonly string[] }) {
  const { t } = useTranslation("settings");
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
  const a = readingAge(oldest);
  const label = a.unit === "now" ? t("usage_left_age_now") : t(`usage_left_age_${a.unit}`, { n: a.n });
  return (
    <span className={`${styles.stripAge} ${isUsageStale(oldest) ? styles.stale : ""}`}>{label}</span>
  );
}

function ClaudeSegment({ refreshToken }: { refreshToken: number }) {
  const { t } = useTranslation("settings");
  const openModal = useAppStore((s) => s.openModal);
  const usage = useAppStore((s) => s.claudeCodeUsage);
  const { fetch } = useClaudeUsage(refreshToken);
  const name = t("usage_provider_claude");

  let view: SegmentView;
  if (!usage) {
    if (fetch.status === "loading") view = { kind: "reading" };
    else if (fetch.status === "error") {
      const signedOut = isClaudeAuthError(fetch.error);
      view = signedOut
        ? {
            kind: "message",
            message: t("usage_left_signed_out_short"),
            action: { label: t("usage_left_sign_in"), onClick: () => openModal("usage") },
          }
        : { kind: "message", message: cleanClaudeAuthError(fetch.error) };
    } else view = { kind: "message", message: t("usage_no_data") };
  } else {
    const buckets = claudeUsageBuckets(usage, {
      session: t("usage_limit_session"),
      weekAll: t("usage_limit_week_all"),
      weekSonnet: t("usage_limit_week_sonnet"),
      weekOpus: t("usage_limit_week_opus"),
      weekModel: (model) => t("usage_limit_week_model", { model }),
      sessionModel: (model) => t("usage_limit_session_model", { model }),
      pctUsed: (pct) => t("usage_pct_used", { pct }),
    });
    view =
      buckets.length === 0
        ? { kind: "message", message: t("usage_no_data") }
        : { kind: "ready", fetchedAtMs: usage.fetched_at, buckets };
  }
  return <Segment name={name} view={view} />;
}

function AccountSegment({
  provider,
  refreshToken,
}: {
  provider: AccountUsageProvider;
  refreshToken: number;
}) {
  const { t } = useTranslation("settings");
  const state = useAccountUsage(provider, refreshToken);
  const name = t(`usage_provider_${provider}`);

  let view: SegmentView;
  if (state.status === "loading") view = { kind: "reading" };
  else if (state.status === "error") view = { kind: "message", message: state.error };
  else if (!state.snapshot || state.snapshot.buckets.length === 0)
    view = { kind: "message", message: t(`usage_${provider}_unavailable`) };
  else
    view = {
      kind: "ready",
      fetchedAtMs: state.snapshot.fetched_at_ms,
      buckets: state.snapshot.buckets,
    };
  return <Segment name={name} view={view} />;
}

/** One provider's tightest window in a single line. */
function Segment({ name, view }: { name: string; view: SegmentView }) {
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
