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
  isOpenLinkAttempt,
  parseDocumentFrameMessage,
} from "./documentFrameMessages";
import { OpenLinkConfirm } from "./OpenLinkConfirm";
import styles from "./DocumentFrame.module.css";

export interface DocumentSelection {
  /**
   * The selected text as the document reported it. The document is
   * agent-written and can post any text here, not only what the user
   * selected: treat it as untrusted input (length-capped, nothing more).
   */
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
  /**
   * Called with the selected text; an empty quote means the selection was
   * cleared. The quote is attacker-controlled (see `DocumentSelection`).
   */
  onSelection?: (selection: DocumentSelection) => void;
  /**
   * Called with a validated, normalised http(s) URL the user asked to open
   * from inside the document. The default asks for confirmation, showing
   * the full URL, then opens it in the system browser. A replacement must
   * show the user where the link goes before opening it.
   */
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
  const [pendingLink, setPendingLink] = useState<string | null>(null);
  const pendingLinkRef = useRef<string | null>(null);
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
    pendingLinkRef.current = null;
    setPendingLink(null);
    const mounted = { documentId, version };
    const messages = createRateLimiter(MESSAGES_PER_SECOND, 1000);
    const links = createRateLimiter(LINKS_PER_WINDOW, LINK_WINDOW_MS);

    const onMessage = (event: MessageEvent) => {
      const frameWindow = frameRef.current?.contentWindow ?? null;
      if (frameWindow === null || event.source !== frameWindow) return;
      if (!messages.allow()) return;
      // Charge every link attempt, valid or not, before checking it.
      const linkAllowed = isOpenLinkAttempt(event.data) ? links.allow() : false;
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
          // Only for a recent gesture while this frame has focus, i.e. the
          // user is interacting with this document right now.
          if (!linkAllowed || !hasUserActivation(navigator)) return;
          if (frameRef.current === null || document.activeElement !== frameRef.current) return;
          const open = onOpenLinkRef.current;
          if (open) open(message.url);
          else if (pendingLinkRef.current === null) {
            pendingLinkRef.current = message.url;
            setPendingLink(message.url);
          }
          break;
        }
      }
    };

    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [documentId, version]);

  const closeLink = () => {
    pendingLinkRef.current = null;
    setPendingLink(null);
  };
  const confirmLink = () => {
    const url = pendingLinkRef.current;
    closeLink();
    if (url !== null) void openUrl(url).catch((err) => console.warn("openUrl failed:", err));
  };

  const style = autoHeight && height !== null ? { height: `${height}px` } : undefined;

  return (
    <>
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
      {pendingLink !== null && (
        <OpenLinkConfirm url={pendingLink} onOpen={confirmLink} onCancel={closeLink} />
      )}
    </>
  );
}
