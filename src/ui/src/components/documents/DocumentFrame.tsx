import { useEffect, useMemo, useRef, useState } from "react";
import { openUrl } from "../../services/tauri";
import { getHotkeyPlatform } from "../../hotkeys/platform";
import {
  DOCUMENT_FRAME_SANDBOX,
  LINK_WINDOW_MS,
  LINKS_PER_WINDOW,
  MESSAGES_PER_SECOND,
  createRateLimiter,
  documentFrameSrc,
  hasUserActivation,
  parseDocumentFrameMessage,
} from "./documentFrameMessages";
import styles from "./DocumentFrame.module.css";

export interface DocumentSelection {
  quote: string;
  documentId: string;
  version: number;
}

export interface DocumentFrameProps {
  documentId: string;
  version: number;
  /** Accessible name of the frame, usually the document title. */
  title: string;
  className?: string;
  /** Size the frame to the document's reported height instead of filling its container. */
  autoHeight?: boolean;
  /** Called with the selected text; an empty quote means the selection was cleared. */
  onSelection?: (selection: DocumentSelection) => void;
  /** Called with a validated http(s) URL. Defaults to opening it in the system browser. */
  onOpenLink?: (url: string) => void;
}

/**
 * The only place an agent-written document is embedded. The document runs in
 * a sandboxed frame (`allow-scripts allow-popups`, opaque origin) served from
 * `claudette-doc://`, and can reach the app only by posting the three
 * validated messages in `documentFrameMessages.ts`. The app never posts
 * anything to the frame.
 */
export function DocumentFrame({
  documentId,
  version,
  title,
  className,
  autoHeight = false,
  onSelection,
  onOpenLink,
}: DocumentFrameProps) {
  const frameRef = useRef<HTMLIFrameElement>(null);
  const [height, setHeight] = useState<number | null>(null);
  const src = useMemo(
    () => documentFrameSrc(documentId, version, getHotkeyPlatform()),
    [documentId, version],
  );

  // Keep the latest callbacks without re-subscribing on every render.
  const onSelectionRef = useRef(onSelection);
  const onOpenLinkRef = useRef(onOpenLink);
  useEffect(() => {
    onSelectionRef.current = onSelection;
    onOpenLinkRef.current = onOpenLink;
  });

  useEffect(() => {
    setHeight(null);
    const mounted = { documentId, version };
    const messages = createRateLimiter(MESSAGES_PER_SECOND, 1000);
    const links = createRateLimiter(LINKS_PER_WINDOW, LINK_WINDOW_MS);

    const onMessage = (event: MessageEvent) => {
      const frameWindow = frameRef.current?.contentWindow ?? null;
      if (frameWindow === null || event.source !== frameWindow) return;
      if (!messages.allow()) return;
      const message = parseDocumentFrameMessage(event, frameWindow, mounted);
      if (message === null) return;
      switch (message.kind) {
        case "height":
          setHeight(message.height);
          break;
        case "selection":
          onSelectionRef.current?.({
            quote: message.quote,
            documentId: message.documentId,
            version: message.version,
          });
          break;
        case "open-link": {
          if (!hasUserActivation(navigator) || !links.allow()) return;
          const open = onOpenLinkRef.current;
          if (open) open(message.url);
          else void openUrl(message.url).catch((err) => console.warn("openUrl failed:", err));
          break;
        }
      }
    };

    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [documentId, version]);

  const style = autoHeight && height !== null ? { height: `${height}px` } : undefined;

  return (
    <iframe
      // A new element per version, so a message from the previous document's
      // window can never be taken for this one.
      key={src}
      ref={frameRef}
      src={src}
      title={title}
      sandbox={DOCUMENT_FRAME_SANDBOX}
      referrerPolicy="no-referrer"
      className={[styles.frame, autoHeight ? styles.auto : styles.fill, className]
        .filter(Boolean)
        .join(" ")}
      style={style}
    />
  );
}
