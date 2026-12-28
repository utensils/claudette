import { type RefObject, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { getSessionCost } from "../../../services/tauri/metrics";
import { useAppStore } from "../../../stores/useAppStore";
import type { SessionCostSummary } from "../../../types/metrics";
import { computeMeterState } from "../contextMeterLogic";
import { formatTokens } from "../formatTokens";
import { useSelectedModelEntry } from "../useSelectedModelEntry";
import { segmentedBand, segmentedColor, stateLabel } from "./segmentedMeterLogic";
import { formatCost } from "./formatCost";
import styles from "./ContextPopover.module.css";

interface ContextPopoverProps {
  sessionId: string;
  onClose: () => void;
  onCompact: () => void;
  onClear: () => void;
  triggerRef?: RefObject<HTMLElement | null>;
}

const SEGMENTS = [
  { labelKey: "context_segment_system" as const, shareKey: "system" as const },
  { labelKey: "context_segment_conversation" as const, shareKey: "conversation" as const },
  { labelKey: "context_segment_files" as const, shareKey: "files" as const },
];

const SEGMENT_COLORS = [
  "var(--text-dim)",
  "var(--accent-primary)",
  "var(--accent-dim)",
];

export function ContextPopover({ sessionId, onClose, onCompact, onClear, triggerRef }: ContextPopoverProps) {
  const { t } = useTranslation("chat");
  const popoverRef = useRef<HTMLDivElement>(null);
  const usage = useAppStore((s) => s.latestTurnUsage[sessionId]);

  const model = useSelectedModelEntry(sessionId);
  const state = computeMeterState(usage, model?.contextWindowTokens);
  const [costResult, setCostResult] = useState<{
    sessionId: string;
    summary: SessionCostSummary | null;
  } | null>(null);

  useEffect(() => {
    let cancelled = false;
    getSessionCost(sessionId)
      .then((summary) => {
        if (!cancelled) {
          setCostResult({ sessionId, summary });
        }
      })
      .catch(() => {
        if (!cancelled) {
          setCostResult({ sessionId, summary: null });
        }
      });
    return () => {
      cancelled = true;
    };
  }, [sessionId, usage]);

  useEffect(() => {
    function handleKey(e: KeyboardEvent) {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      }
    }
    window.addEventListener("keydown", handleKey);
    return () => window.removeEventListener("keydown", handleKey);
  }, [onClose]);

  useEffect(() => {
    function handleClick(e: MouseEvent) {
      const target = e.target as Node;
      if (triggerRef?.current?.contains(target)) return;
      if (popoverRef.current && !popoverRef.current.contains(target)) {
        onClose();
      }
    }
    document.addEventListener("mousedown", handleClick);
    return () => document.removeEventListener("mousedown", handleClick);
  }, [onClose, triggerRef]);

  if (!state) return null;

  const ratio = state.totalTokens / state.capacity;
  const band = segmentedBand(ratio);
  const color = segmentedColor(band);
  const remaining = state.capacity - state.totalTokens;
  const sessionSummary =
    costResult && costResult.sessionId === sessionId ? costResult.summary : null;
  const sessionCostLabel =
    sessionSummary && sessionSummary.costUsd !== null
      ? `${sessionSummary.hasEstimated ? "~" : ""}${formatCost(sessionSummary.costUsd)}`
      : "—";

  const baseSystemShare = 0.08;
  const baseFilesShare = 0.07;
  const fixedTotal = baseSystemShare + baseFilesShare;
  const scale = fixedTotal > 0 ? Math.min(1, ratio / fixedTotal) : 0;
  const systemShare = baseSystemShare * scale;
  const filesShare = baseFilesShare * scale;
  const convShare = Math.max(0, ratio - systemShare - filesShare);
  const shares = [systemShare, convShare, filesShare];

  return (
    <div ref={popoverRef} className={styles.popover}>
      <div className={styles.header}>
        <span className={styles.caption}>{t("context_caption")}</span>
        <span className={styles.stateLabel} style={{ color }}>{stateLabel(ratio)}</span>
      </div>

      <div className={styles.bigReadout}>
        <span className={styles.bigNumber}>{formatTokens(state.totalTokens)}</span>
        <span className={styles.bigDenom}>{t("context_capacity_tokens", { capacity: formatTokens(state.capacity) })}</span>
      </div>

      <div className={styles.bar}>
        {shares.map((share, i) => (
          <div
            key={i}
            className={styles.barSegment}
            style={{
              width: `${share * 100}%`,
              background: SEGMENT_COLORS[i],
            }}
          />
        ))}
      </div>

      <div className={styles.segmentList}>
        {SEGMENTS.map((seg, i) => (
          <div key={i} className={styles.segmentRow}>
            <div className={styles.segmentLabel}>
              <span
                className={styles.segmentDot}
                style={{ background: SEGMENT_COLORS[i] }}
              />
              <span>{t(seg.labelKey)}</span>
            </div>
            <span className={styles.segmentValue}>
              {formatTokens(Math.trunc(shares[i] * state.capacity))}
            </span>
          </div>
        ))}
      </div>

      <div className={styles.footer}>
        <div className={styles.footerCol}>
          <span className={styles.footerCaption}>{t("context_remaining")}</span>
          <span className={styles.footerValue}>
            {formatTokens(Math.max(0, remaining))}
          </span>
        </div>
        <div className={styles.footerColRight}>
          <span className={styles.footerCaption}>{t("context_this_session")}</span>
          <span className={styles.footerValue} data-testid="context-session-cost">
            {sessionCostLabel}
          </span>
        </div>
      </div>

      <div className={styles.actions}>
        <button
          type="button"
          className={styles.actionBtn}
          onClick={() => { onCompact(); onClose(); }}
        >
          {t("context_compact")}
        </button>
        <button
          type="button"
          className={styles.actionBtn}
          onClick={() => { onClear(); onClose(); }}
        >
          {t("context_clear")}
        </button>
      </div>
    </div>
  );
}
