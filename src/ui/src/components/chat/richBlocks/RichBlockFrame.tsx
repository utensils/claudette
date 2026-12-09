import { useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Icon, type IconName } from "../../ui";
import { CopyButton } from "../../shared/CopyButton";
import { CodeBlockCollapsibleContext } from "../codeBlockCollapse";
import type { RichBlockKind } from "./types";
import styles from "./RichBlock.module.css";

export const KIND_GLYPH: Record<RichBlockKind, IconName> = {
  metrics: "usage",
  chart: "activity",
  table: "file-sheet",
  status: "lines",
};

interface FrameProps {
  kind: RichBlockKind;
  caption: ReactNode;
  /** The original fence as a normal code block, for the source toggle. */
  fallback: ReactNode;
  /** Text the copy action puts on the clipboard (CSV or Markdown). */
  copyText?: () => string | null;
  footer?: ReactNode;
  children: ReactNode;
}

/** The card every drawn block sits in: glyph, caption, copy and
 *  view-source actions, body, optional footer. */
export function RichBlockFrame({ kind, caption, fallback, copyText, footer, children }: FrameProps) {
  const { t } = useTranslation("chat");
  const [showSource, setShowSource] = useState(false);
  return (
    <figure className={styles.block} data-rich-block={kind}>
      <figcaption className={styles.header}>
        <Icon name={KIND_GLYPH[kind]} size={14} className={styles.glyph} />
        <span className={styles.caption}>{caption}</span>
        <span className={styles.actions}>
          {copyText && (
            <CopyButton
              variant="bare"
              className={styles.action}
              source={copyText}
              tooltip={{ copy: t("rich_block_copy"), copied: t("rich_block_copied") }}
              ariaLabel={t("rich_block_copy")}
            />
          )}
          <button
            type="button"
            className={styles.action}
            aria-pressed={showSource}
            aria-label={t("rich_block_view_source")}
            title={t(showSource ? "rich_block_hide_source" : "rich_block_view_source")}
            onClick={() => setShowSource((v) => !v)}
          >
            <Icon name="code" size={14} />
          </button>
        </span>
      </figcaption>
      {showSource ? (
        <div className={styles.source}>
          <CodeBlockCollapsibleContext.Provider value={false}>
            {fallback}
          </CodeBlockCollapsibleContext.Provider>
        </div>
      ) : (
        <>
          <div className={styles.body}>{children}</div>
          {footer && <div className={styles.footer}>{footer}</div>}
        </>
      )}
    </figure>
  );
}

/** Shown in place of a block that didn't validate (or whose file didn't
 *  load): the error naming the field, then the source as a code block. */
export function RichBlockError({
  kind,
  error,
  fallback,
}: {
  kind: RichBlockKind;
  error: string;
  fallback: ReactNode;
}) {
  const { t } = useTranslation("chat");
  return (
    <figure className={styles.block} data-rich-block={kind} data-rich-block-state="error">
      <figcaption className={styles.header}>
        <Icon name="warning" size={14} className={styles.glyph} />
        <span className={styles.caption}>{t(`rich_block_failed_${kind}`)}</span>
      </figcaption>
      <div className={styles.error} role="alert">
        {error}
      </div>
      <div className={styles.source}>
        <CodeBlockCollapsibleContext.Provider value={false}>
          {fallback}
        </CodeBlockCollapsibleContext.Provider>
      </div>
    </figure>
  );
}

const SKELETON_BARS = [38, 52, 46, 64, 58, 72];

/** Placeholder while the fence is still streaming in. */
export function RichBlockSkeleton({ kind }: { kind: RichBlockKind }) {
  const { t } = useTranslation("chat");
  return (
    <figure className={styles.block} data-rich-block={kind} data-rich-block-state="drawing" aria-busy="true">
      <figcaption className={styles.header}>
        <Icon name={KIND_GLYPH[kind]} size={14} className={styles.glyph} />
        <span className={styles.caption}>{t(`rich_block_drawing_${kind}`)}</span>
      </figcaption>
      <div className={styles.body}>
        <div className={styles.skeleton} aria-hidden="true">
          {SKELETON_BARS.map((h, i) => (
            <div key={i} className={styles.skeletonBar} style={{ height: `${h}%` }} />
          ))}
        </div>
      </div>
    </figure>
  );
}
