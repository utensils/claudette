import { useEffect, useMemo, useRef, useState } from "react";
import { openUrl } from "../../services/tauri";
import { getHotkeyPlatform } from "../../hotkeys/platform";
import {
  DOCUMENT_FRAME_SANDBOX,
  LINK_WINDOW_MS,
  LINKS_PER_WINDOW,
  MESSAGES_PER_SECOND,
  RECEIVED_FRAME_ACCEPTS,
  createRateLimiter,
  documentFrameSrc,
  type DocumentNamespace,
  choiceActivation,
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

/**
 * Choose clicked in a document's choice block. Every field is written by the
 * document (validated for type, length and control characters only): show
 * it as quoted data, never act on it beyond a pill the user sends.
 */
export interface DocumentChoice {
  optionId: string;
  optionName: string;
  caption: string;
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
   * Runs only after the user confirmed opening a link from the document
   * (D25: every document link is confirmed, showing the full normalised
   * URL). Receives that URL. Defaults to opening it in the system browser.
   * There is no way to skip the confirmation.
   */
  onOpenLink?: (url: string) => void;
  /**
   * Called when the user clicks Choose in a choice block, only right after a
   * gesture while this frame has focus. Without it, Choose in this frame
   * does nothing (the library's review view, thumbnails). The fields are
   * attacker-controlled (see `DocumentChoice`).
   */
  onChoice?: (choice: DocumentChoice) => void;
  /**
   * `false` makes the frame a picture of the document: it reports its
   * height, but selection and open-link messages are ignored (no
   * confirmation, no callbacks), and the frame is out of the tab order.
   * Used by `DocumentThumbnail`. Defaults to `true`. Validation and the
   * sandbox are the same either way.
   */
  interactive?: boolean;
  /**
   * `"received"` loads a document received through the relay (D82) from its
   * own namespace; `documentId` is then the received id. Same sandbox and
   * message checks, and then only the kinds in `RECEIVED_FRAME_ACCEPTS` are
   * acted on (D97): the frame reports its height, while selections, Choose
   * picks and links are dropped, so `onSelection`, `onChoice` and
   * `onOpenLink` are never called and no link confirmation is shown.
   */
  namespace?: DocumentNamespace;
}

/** Longest a frame stays hidden waiting for its document (see `revealed`). */
export const REVEAL_TIMEOUT_MS = 1000;

/**
 * The only place an agent-written document is embedded. The document runs in
 * a sandboxed frame (`allow-scripts allow-popups`, opaque origin) served from
 * `claudette-doc://`, and can reach the app only by posting the four
 * validated messages in `documentFrameMessages.ts`. The app never posts
 * anything to the frame.
 *
 * The outer box takes the layout (`className`, the height); the frame fills
 * it at the UI font size's scale (see `DocumentFrame.module.css`).
 */
export function DocumentFrame({
  documentId,
  version,
  title,
  className,
  autoHeight = false,
  onSelection,
  onOpenLink,
  onChoice,
  interactive = true,
  namespace = "documents",
}: DocumentFrameProps) {
  const frameRef = useRef<HTMLIFrameElement>(null);
  const [height, setHeight] = useState<number | null>(null);
  const [pendingLink, setPendingLink] = useState<string | null>(null);
  const pendingLinkRef = useRef<string | null>(null);
  const src = useMemo(
    () => documentFrameSrc(documentId, version, getHotkeyPlatform(), namespace),
    [documentId, version, namespace],
  );
  // Until its document has styles, WebKit paints a frame white, which flashes
  // in a dark theme. So the frame is transparent until the document first
  // reports its height or loads, or for `REVEAL_TIMEOUT_MS` when it waits on
  // something slow. Keyed by `src`: another version starts hidden again.
  const [revealedSrc, setRevealedSrc] = useState<string | null>(null);
  const revealed = revealedSrc === src;
  useEffect(() => {
    const timer = setTimeout(() => setRevealedSrc(src), REVEAL_TIMEOUT_MS);
    return () => {
      clearTimeout(timer);
      setRevealedSrc(null);
    };
  }, [src]);

  // Keep the latest callbacks without re-subscribing on every render.
  const onSelectionRef = useRef(onSelection);
  const onOpenLinkRef = useRef(onOpenLink);
  const onChoiceRef = useRef(onChoice);
  useEffect(() => {
    onSelectionRef.current = onSelection;
    onOpenLinkRef.current = onOpenLink;
    onChoiceRef.current = onChoice;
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
      // A received document is someone else's content: its frame is heard
      // only for the kinds on the allowlist (D97), whatever the caller passed.
      if (namespace === "received" && !RECEIVED_FRAME_ACCEPTS[message.kind]) return;
      switch (message.kind) {
        case "height":
          setHeight(message.height);
          setRevealedSrc(src);
          break;
        case "selection":
          if (!interactive) return;
          onSelectionRef.current?.({
            quote: message.quote,
            documentId: message.documentId,
            version: message.version,
          });
          break;
        case "open-link": {
          if (!interactive) return;
          // Only for a recent gesture while this frame has focus, i.e. the
          // user is interacting with this document right now.
          if (!linkAllowed || !hasUserActivation(navigator)) return;
          if (frameRef.current === null || document.activeElement !== frameRef.current) return;
          if (pendingLinkRef.current === null) {
            pendingLinkRef.current = message.url;
            setPendingLink(message.url);
          }
          break;
        }
        case "choice": {
          if (!interactive) return;
          // Like a link, for a gesture in this frame just now, except that a
          // webview without the activation API accepts it (see
          // choiceActivation).
          if (choiceActivation(navigator) === "inactive") {
            console.debug("[documents] dropped a Choose pick: no recent user gesture");
            return;
          }
          if (frameRef.current === null || document.activeElement !== frameRef.current) return;
          onChoiceRef.current?.({
            optionId: message.optionId,
            optionName: message.optionName,
            caption: message.caption,
            documentId: message.documentId,
            version: message.version,
          });
          break;
        }
      }
    };

    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [documentId, version, interactive, src, namespace]);

  const closeLink = () => {
    pendingLinkRef.current = null;
    setPendingLink(null);
  };
  const confirmLink = () => {
    const url = pendingLinkRef.current;
    closeLink();
    if (url === null) return;
    const open = onOpenLinkRef.current;
    if (open) open(url);
    else void openUrl(url).catch((err) => console.warn("openUrl failed:", err));
  };

  const style = autoHeight && height !== null ? { height: `${height}px` } : undefined;

  return (
    <>
      <div
        className={[styles.box, autoHeight ? styles.auto : styles.fill, className]
          .filter(Boolean)
          .join(" ")}
        style={style}
      >
        <iframe
          // A new element per version, so a message from the previous document's
          // window can never be taken for this one.
          key={src}
          ref={frameRef}
          src={src}
          title={title}
          tabIndex={interactive ? undefined : -1}
          sandbox={DOCUMENT_FRAME_SANDBOX}
          referrerPolicy="no-referrer"
          className={styles.frame}
          data-revealed={revealed}
          onLoad={() => setRevealedSrc(src)}
          style={style}
        />
      </div>
      {pendingLink !== null && (
        <OpenLinkConfirm url={pendingLink} onOpen={confirmLink} onCancel={closeLink} />
      )}
    </>
  );
}
