import { type RefObject, useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";

import type { UsageSnapshot } from "../../../types/usage";
import { UsageBucketList } from "../../usage/UsageBucketList";
import styles from "./UsagePopover.module.css";

interface UsagePopoverProps {
  onClose: () => void;
  triggerRef?: RefObject<HTMLElement | null>;
  snapshot: UsageSnapshot;
  /** Key of the bucket the compact indicator is currently surfacing —
   *  highlighted in the list so the user can match the chip to a row. */
  activeBucketKey?: string;
}

export function UsagePopover({
  onClose,
  triggerRef,
  snapshot,
  activeBucketKey,
}: UsagePopoverProps) {
  const { t } = useTranslation("chat");
  const popoverRef = useRef<HTMLDivElement>(null);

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

  return (
    <div
      ref={popoverRef}
      className={styles.popover}
      role="dialog"
      aria-label={t("usage_popover_aria", { source: snapshot.source_label })}
    >
      <div className={styles.header}>
        <span className={styles.caption}>{t("usage_caption")}</span>
        <span className={styles.tier}>{snapshot.source_label}</span>
      </div>

      <UsageBucketList
        buckets={snapshot.buckets}
        activeBucketKey={activeBucketKey}
      />

      {snapshot.note && <div className={styles.footnote}>{snapshot.note}</div>}
    </div>
  );
}
