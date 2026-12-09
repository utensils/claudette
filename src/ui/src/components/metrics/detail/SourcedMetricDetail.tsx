import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { getMetricDetail } from "../../../services/tauri/metrics";
import { Button, Icon } from "../../ui";
import { MetricDetailFrame } from "./MetricDetailFrame";
import {
  isNotAvailable,
  sourceColumns,
  sourceSplitOptions,
  wireSplit,
  type DetailExtras,
  type MetricDetailSource,
} from "./metricSources";
import type { DetailRange, DetailRow, MetricDetailLoader } from "./types";
import frameStyles from "./MetricDetailFrame.module.css";
import styles from "./SourcedMetricDetail.module.css";

export interface SourcedMetricDetailProps {
  source: MetricDetailSource;
  /** The tile's number and context, for the dashboard's range. */
  value: ReactNode;
  context?: readonly ReactNode[];
  initialRange: DetailRange;
  chartTitle: string;
  onOpenSession: (row: DetailRow) => void;
  onClose: () => void;
}

/**
 * The detail frame fed by `get_metric_detail` for one metric, plus what
 * the frame has no slot for: the list's "N of M" when the backend capped
 * it, each repository's share, and the "not recorded yet" state a metric
 * shows while the backend can't answer it (Tokens, until per-turn usage).
 */
export function SourcedMetricDetail({
  source,
  value,
  context = [],
  initialRange,
  chartTitle,
  onOpenSession,
  onClose,
}: SourcedMetricDetailProps) {
  const { t, i18n } = useTranslation("dashboard");
  const [extras, setExtras] = useState<DetailExtras | null>(null);
  const [unavailable, setUnavailable] = useState(false);
  const seq = useRef(0);
  const lang = i18n.language;
  const { metric } = source;

  // Stable per source and language: the frame refetches when `load` changes.
  const load = useCallback<MetricDetailLoader>(
    async ({ range, split }) => {
      const id = ++seq.current;
      setExtras(null);
      try {
        const detail = await getMetricDetail(
          source.metric,
          range === "all" ? undefined : range,
          wireSplit(source, split),
        );
        const built = source.build(detail, { t, lang, split });
        // A newer range or split owns the extras now.
        if (id === seq.current) setExtras(built.extras);
        return built.data;
      } catch (error) {
        if (id === seq.current && source.unavailableKey && isNotAvailable(error)) {
          setUnavailable(true);
        }
        throw error;
      }
    },
    [source, t, lang],
  );

  const splitOptions = useMemo(() => sourceSplitOptions(source, t), [source, t]);
  const columns = useMemo(() => sourceColumns(source, t), [source, t]);

  if (unavailable && source.unavailableKey) {
    return (
      <Unavailable message={t(source.unavailableKey)} value={value} context={context} onClose={onClose} />
    );
  }

  const capped = extras && extras.total > extras.shown;
  return (
    <>
      <MetricDetailFrame
        value={value}
        context={context}
        initialRange={initialRange}
        splitOptions={splitOptions}
        load={load}
        columns={columns}
        chartTitle={chartTitle}
        formatValue={source.formatValue}
        onOpenSession={onOpenSession}
        onClose={onClose}
      />
      {capped && (
        <p className={styles.cap} data-testid="detail-cap">
          {t(`detail_${metric}_shown`, { shown: extras.shown, total: extras.total })}
        </p>
      )}
      {extras && extras.repositories.length > 0 && (
        <section className={styles.shares} aria-label={t(`detail_${metric}_share_title`)}>
          <h4 className={styles.sharesTitle}>{t(`detail_${metric}_share_title`)}</h4>
          <ul className={styles.shareList}>
            {extras.repositories.map((r) => (
              <li key={r.key} className={styles.share} data-repo={r.key}>
                <span className={styles.shareName}>{r.name}</span>
                <span className={styles.shareTrack} aria-hidden="true">
                  <span className={styles.shareBar} style={{ width: `${Math.round(r.share * 100)}%` }} />
                </span>
                <span className={styles.shareValue}>{r.value}</span>
                <span className={styles.sharePct}>{Math.round(r.share * 100)}%</span>
              </li>
            ))}
          </ul>
        </section>
      )}
    </>
  );
}

/** The tile's own number and a plain "not recorded yet" note: never a
 *  made-up chart. */
function Unavailable({
  message,
  value,
  context,
  onClose,
}: {
  message: string;
  value: ReactNode;
  context: readonly ReactNode[];
  onClose: () => void;
}) {
  const { t } = useTranslation("dashboard");
  const closeRef = useRef<HTMLButtonElement>(null);
  // The frame held focus; keep it inside the dialog now the frame is gone.
  useEffect(() => {
    closeRef.current?.focus();
  }, []);
  return (
    <div className={frameStyles.frame} data-testid="detail-unavailable">
      <div className={frameStyles.top}>
        <div className={frameStyles.headline}>
          <span className={frameStyles.value} data-testid="detail-value">
            {value}
          </span>
          {context.slice(0, 2).map((line, i) => (
            <span key={i} className={frameStyles.context}>
              {line}
            </span>
          ))}
        </div>
        <div className={frameStyles.actions}>
          <Button ref={closeRef} size="sm" variant="ghost" aria-label={t("detail_close")} onClick={onClose}>
            <Icon name="close" size={16} />
          </Button>
        </div>
      </div>
      <p className={styles.unavailable}>{message}</p>
    </div>
  );
}
