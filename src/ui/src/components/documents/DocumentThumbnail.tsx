import { useEffect, useRef, useState } from "react";
import { DocumentFrame } from "./DocumentFrame";
import { requestThumbnailSlot, type ThumbnailSlotHandle } from "./thumbnailSlots";
import styles from "./DocumentThumbnail.module.css";

/** The size the document is laid out at before it is scaled into the box. */
export const THUMBNAIL_VIRTUAL_WIDTH = 1280;
export const THUMBNAIL_VIRTUAL_HEIGHT = 800;
/** How far outside the viewport a thumbnail starts loading. */
const NEAR_VIEWPORT_MARGIN = "200px";
/** Scale used until the box has been measured (and where nothing is laid out). */
const FALLBACK_SCALE = 0.25;

/** The nearest ancestor that scrolls vertically. An intersection observer's
 *  margin only reaches past the root, and a scrolling ancestor clips what is
 *  beyond it, so the preload margin works only with that ancestor as root. */
function scrollParent(el: HTMLElement): HTMLElement | null {
  for (let p = el.parentElement; p; p = p.parentElement) {
    const overflowY = getComputedStyle(p).overflowY;
    if (overflowY === "auto" || overflowY === "scroll") return p;
  }
  return null;
}

export interface DocumentThumbnailProps {
  documentId: string;
  version: number;
  className?: string;
}

/**
 * A picture of a document: the real sandboxed `DocumentFrame`, laid out at
 * 1280x800 and scaled down into the box, with no way to interact with it
 * (D29). Nothing is cached; the frame loads when the thumbnail is near the
 * viewport, unloads when it leaves, and at most `MAX_LIVE_THUMBNAILS` are
 * live at once, so a long list never runs every document's scripts. Cards
 * on screen get slots before cards only inside the preload margin.
 *
 * The frame sits in an inert, pointer-less, hidden-from-assistive-tech
 * wrapper and gets no selection or link handlers, so a thumbnail can never
 * open a link or report a selection. The box has a token-styled placeholder
 * underneath for when the frame is not mounted.
 */
export function DocumentThumbnail({ documentId, version, className }: DocumentThumbnailProps) {
  const boxRef = useRef<HTMLDivElement>(null);
  const handleRef = useRef<ThumbnailSlotHandle | null>(null);
  const [near, setNear] = useState(false);
  const [visible, setVisible] = useState(false);
  const [live, setLive] = useState(false);
  const [scale, setScale] = useState(FALLBACK_SCALE);

  useEffect(() => {
    const box = boxRef.current;
    if (!box) return;
    const observers: IntersectionObserver[] = [];
    const scroller = scrollParent(box);
    if (typeof IntersectionObserver !== "undefined") {
      // One watches a margin around the viewport (when to load), the other
      // the viewport itself (who gets a slot first).
      for (const [margin, set] of [
        [NEAR_VIEWPORT_MARGIN, setNear],
        ["0px", setVisible],
      ] as const) {
        const observer = new IntersectionObserver(
          (entries) => {
            const last = entries[entries.length - 1];
            if (last) set(last.isIntersecting);
          },
          { root: scroller, rootMargin: margin },
        );
        observer.observe(box);
        observers.push(observer);
      }
    }
    let resizer: ResizeObserver | undefined;
    if (typeof ResizeObserver !== "undefined") {
      resizer = new ResizeObserver((entries) => {
        const width = entries[entries.length - 1]?.contentRect.width ?? 0;
        if (width > 0) setScale(width / THUMBNAIL_VIRTUAL_WIDTH);
      });
      resizer.observe(box);
    }
    return () => {
      for (const observer of observers) observer.disconnect();
      resizer?.disconnect();
    };
  }, []);

  const visibleRef = useRef(visible);
  useEffect(() => {
    visibleRef.current = visible;
    handleRef.current?.setPriority(visible ? "visible" : "margin");
  }, [visible]);

  const wanted = near || visible;
  useEffect(() => {
    if (!wanted) return;
    const handle = requestThumbnailSlot({
      priority: visibleRef.current ? "visible" : "margin",
      onGrant: () => setLive(true),
      onRevoke: () => setLive(false),
    });
    handleRef.current = handle;
    return () => {
      handle.release();
      handleRef.current = null;
      setLive(false);
    };
  }, [wanted, documentId, version]);

  return (
    <div
      ref={boxRef}
      className={[styles.box, className].filter(Boolean).join(" ")}
      data-testid="document-thumbnail"
      data-live={live ? "true" : "false"}
    >
      {live && (
        <div className={styles.inert} aria-hidden="true" inert>
          <div
            className={styles.stage}
            style={{
              width: THUMBNAIL_VIRTUAL_WIDTH,
              height: THUMBNAIL_VIRTUAL_HEIGHT,
              transform: `scale(${scale})`,
            }}
          >
            {/* No title: the wrapper is aria-hidden and the card names the document. */}
            <DocumentFrame
              documentId={documentId}
              version={version}
              title=""
              interactive={false}
            />
          </div>
        </div>
      )}
    </div>
  );
}
