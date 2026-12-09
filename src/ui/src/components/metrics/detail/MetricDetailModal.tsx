import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import { Modal } from "../../modals/Modal";
import { MetricDetailFrame } from "./MetricDetailFrame";
import { METRIC_DETAIL_SOURCES } from "./metricSources";
import { SourcedMetricDetail } from "./SourcedMetricDetail";
import { detailColumns, METRIC_DETAIL_CONFIGS, metricHeadline, splitOptions } from "./metricConfigs";
import {
  DETAIL_RANGES,
  EMPTY_DETAIL,
  METRIC_KEYS,
  type DetailRange,
  type DetailRow,
  type MetricDetailLoader,
  type MetricKey,
} from "./types";
import styles from "./MetricDetailFrame.module.css";

function readMetric(value: unknown): MetricKey | null {
  return METRIC_KEYS.find((k) => k === value) ?? null;
}

function readRange(value: unknown): DetailRange | null {
  return DETAIL_RANGES.find((r) => r === value) ?? null;
}

/** Placeholder until per-metric data lands: an empty chart and table. */
const placeholderLoad: MetricDetailLoader = () => Promise.resolve(EMPTY_DETAIL);

/** A dashboard tile's detail modal: the shared frame with that tile's
 *  title, split choices, columns and current number. */
export function MetricDetailModal({ load }: { load?: MetricDetailLoader } = {}) {
  const { t } = useTranslation("dashboard");
  const modalData = useAppStore((s) => s.modalData);
  const dashboardRange = useAppStore((s) => s.dashboardRange);
  const metrics = useAppStore((s) => s.dashboardMetrics);
  const closeModal = useAppStore((s) => s.closeModal);
  const selectWorkspace = useAppStore((s) => s.selectWorkspace);
  const selectSession = useAppStore((s) => s.selectSession);
  const metric = readMetric(modalData.metric);
  const navigated = useRef(false);
  // Fixed at open: the modal's own range moves independently afterwards.
  const [initialRange] = useState<DetailRange>(() => readRange(modalData.range) ?? dashboardRange);

  // Escape, the close button and the backdrop all return focus to the
  // tile that opened the modal, unless a row opened a session instead.
  useEffect(() => {
    if (!metric) return;
    return () => {
      if (navigated.current) return;
      const tile = document.querySelector<HTMLElement>(`[data-metric-tile="${metric}"]`);
      tile?.focus();
    };
  }, [metric]);

  const openSession = useCallback(
    (row: DetailRow) => {
      // A row with no chat to return to (deleted workspace, moved chat)
      // carries empty ids and stays put.
      if (!row.workspaceId || !row.sessionId) return;
      navigated.current = true;
      closeModal();
      selectWorkspace(row.workspaceId);
      selectSession(row.workspaceId, row.sessionId);
    },
    [closeModal, selectWorkspace, selectSession],
  );

  if (!metric) return null;
  const config = METRIC_DETAIL_CONFIGS[metric];
  const headline = metricHeadline(metric, metrics, t);
  const title = t(config.titleKey);
  // An explicit `load` wins; otherwise a metric wired to get_metric_detail
  // uses its source, and the rest keep the placeholder.
  const source = load ? undefined : METRIC_DETAIL_SOURCES[metric];

  return (
    <Modal title={title} onClose={closeModal} bodyScroll cardClassName={styles.card}>
      {source ? (
        <SourcedMetricDetail
          source={source}
          value={headline.value}
          context={headline.context}
          initialRange={initialRange}
          chartTitle={t("detail_chart_title", { metric: title })}
          onOpenSession={openSession}
          onClose={closeModal}
        />
      ) : (
        <MetricDetailFrame
          value={headline.value}
          context={headline.context}
          initialRange={initialRange}
          splitOptions={splitOptions(config, t)}
          load={load ?? placeholderLoad}
          columns={detailColumns(config, t)}
          chartTitle={t("detail_chart_title", { metric: title })}
          formatValue={config.formatValue}
          onOpenSession={openSession}
          onClose={closeModal}
        />
      )}
    </Modal>
  );
}
