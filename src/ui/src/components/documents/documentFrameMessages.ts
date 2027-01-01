/**
 * Pure helpers for `DocumentFrame`: the frame URL, the sandbox, and the
 * validation of every message a document frame posts to the app.
 *
 * A document runs agent-written JavaScript in a sandboxed frame with an
 * opaque origin. Its own scripts share a window with the injected bridge, so
 * any message may be forged. A message is acted on only when it comes from
 * the mounted frame's window (`event.source`; the origin is always "null"),
 * matches the mounted document id and version, has one of four known kinds,
 * and passes the size checks below.
 */
import {
  MAX_CHOICE_CAPTION_LENGTH,
  MAX_CHOICE_ID_LENGTH,
  MAX_CHOICE_NAME_LENGTH,
} from "../blocks/elements/documentChoice";

/** The iframe `sandbox` attribute. Never add `allow-same-origin` or `allow-forms`. */
export const DOCUMENT_FRAME_SANDBOX = "allow-scripts allow-popups";

/** Longest selection quote accepted, in UTF-16 code units. */
export const MAX_QUOTE_LENGTH = 2000;

/** Tallest frame height accepted, in CSS pixels. */
export const MAX_FRAME_HEIGHT = 100_000;

/** Longest link accepted, before and after normalisation. */
export const MAX_URL_LENGTH = 2048;

export interface MountedDocument {
  documentId: string;
  version: number;
}

export type DocumentFrameMessage =
  | { kind: "height"; height: number }
  | { kind: "selection"; quote: string; documentId: string; version: number }
  | { kind: "open-link"; url: string }
  | {
      kind: "choice";
      optionId: string;
      optionName: string;
      caption: string;
      documentId: string;
      version: number;
    };

/**
 * Which message kinds a received document's frame may act on (D97). An
 * allowlist: a received document is someone else's content, so only its
 * height report is accepted. A selection or a Choose pick would carry the
 * sender's text into an agent prompt or the composer, and a link would open
 * a sender-chosen URL behind a dialog that does not name the sender.
 * Keyed by every kind, so a new one does not compile until it is decided
 * here.
 */
export const RECEIVED_FRAME_ACCEPTS: Record<DocumentFrameMessage["kind"], boolean> = {
  height: true,
  selection: false,
  "open-link": false,
  choice: false,
};

export const DOCUMENT_SCHEME = "claudette-doc";

// Match the local URLs returned by the document tools (documents/protocol.rs).
// The block kit and received documents live in separate namespaces.
const DOCUMENT_URL = /^claudette-doc:\/\/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\/v([1-9]\d{0,9})$/;

export function parseDocumentLink(href: string): MountedDocument | null {
  const match = DOCUMENT_URL.exec(href);
  if (!match || Number(match[2]) > 0xffffffff) return null;
  return { documentId: match[1], version: Number(match[2]) };
}

/** Match whole addresses in prose without accepting a prefix of a longer URL. */
export function findDocumentLinks(text: string) {
  if (!text.includes("claudette-doc://")) return [];
  const links = [];
  for (const match of text.matchAll(/(?:^|[\s([<"'])(claudette-doc:\/\/[^\s<>"']+)/g)) {
    const href = match[1].replace(/[.,;:!)\]]+$/, "");
    const target = parseDocumentLink(href);
    if (!target) continue;
    const start = match.index + match[0].length - match[1].length;
    links.push({ start, end: start + href.length, href, ...target });
  }
  return links;
}

export type DocumentFramePlatform = "mac" | "linux" | "windows";

/** Which documents a frame loads from: the user's own, or those received
 *  through the relay (D82), which the Rust handler looks up apart. */
export type DocumentNamespace = "documents" | "received";

/**
 * The URL a frame loads for one document version. WebView2 cannot load a
 * custom scheme directly, so Windows uses Tauri's `http://<scheme>.localhost`
 * form; the Rust handler accepts both. A received document is under
 * `received/` (`claudette-doc://received/<id>/v<n>`, Windows
 * `http://claudette-doc.localhost/received/<id>/v<n>`).
 */
export function documentFrameSrc(
  documentId: string,
  version: number,
  platform: DocumentFramePlatform,
  namespace: DocumentNamespace = "documents",
): string {
  const id = encodeURIComponent(documentId);
  if (namespace === "received") {
    return platform === "windows"
      ? `http://claudette-doc.localhost/received/${id}/v${version}`
      : `claudette-doc://received/${id}/v${version}`;
  }
  return platform === "windows"
    ? `http://claudette-doc.localhost/${id}/v${version}`
    : `claudette-doc://${id}/v${version}`;
}

/**
 * RFC 3986 unreserved and reserved characters, plus `%` for escapes. Both the
 * input and the normalised result must stay inside it, so whitespace,
 * control characters, quotes, `|`, `^`, backslashes and non-ASCII are refused
 * rather than silently stripped or re-encoded.
 */
const URL_SAFE = /^[A-Za-z0-9\-._~:/?#[\]@!$&'()*+,;=%]+$/;

/** Every `%` starts a two-digit hex escape. */
const BAD_ESCAPE = /%(?![0-9A-Fa-f]{2})/;

/**
 * The normalised `href` of an `http:` or `https:` link that may be handed to
 * the system browser, or `null`. Refuses anything that does not parse, any
 * other scheme, credentials, a missing host, a malformed `%` escape, and
 * any character outside the RFC 3986 set before or after normalisation. Callers must open the returned string, never the input.
 */
export function toOpenableUrl(raw: unknown): string | null {
  if (typeof raw !== "string" || raw.length > MAX_URL_LENGTH || !URL_SAFE.test(raw)) {
    return null;
  }
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    return null;
  }
  if (url.protocol !== "http:" && url.protocol !== "https:") return null;
  if (url.username !== "" || url.password !== "") return null;
  if (url.hostname === "") return null;
  const href = url.href;
  if (href.length > MAX_URL_LENGTH || !URL_SAFE.test(href) || BAD_ESCAPE.test(href)) {
    return null;
  }
  return href;
}

// eslint-disable-next-line no-control-regex
const CONTROL_CHARS = /[\u0000-\u001f\u007f-\u009f]/;

// Bidi embeddings, overrides and isolates: removed so a pill cannot render
// its text in an order other than the one it was posted in.
const BIDI_CONTROLS = /[\u202a-\u202e\u2066-\u2069]/g;

/**
 * A choice field as the pill will show it: a string of 1..`max` UTF-16
 * units with no control characters and not blank, with bidi controls
 * removed. Anything else drops the whole message (nothing is clipped here,
 * so the pill shows what the document posted, less the bidi controls).
 */
function choiceText(value: unknown, max: number): string | null {
  if (typeof value !== "string" || value.length > max) return null;
  const text = value.replace(BIDI_CONTROLS, "");
  if (text.trim() === "" || CONTROL_CHARS.test(text)) return null;
  return text;
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const proto: unknown = Object.getPrototypeOf(value);
  return proto === Object.prototype || proto === null;
}

/**
 * The validated message, or `null` when it must be ignored.
 *
 * @param frameWindow the mounted iframe's `contentWindow`
 */
export function parseDocumentFrameMessage(
  event: { source: unknown; data: unknown },
  frameWindow: unknown,
  mounted: MountedDocument,
): DocumentFrameMessage | null {
  if (frameWindow == null || event.source !== frameWindow) return null;
  const data = event.data;
  if (!isPlainObject(data) || data.claudetteDoc !== 1) return null;
  if (data.documentId !== mounted.documentId || data.version !== mounted.version) return null;

  switch (data.kind) {
    case "height": {
      const height = data.height;
      if (typeof height !== "number" || !Number.isFinite(height)) return null;
      if (height < 0 || height > MAX_FRAME_HEIGHT) return null;
      return { kind: "height", height: Math.ceil(height) };
    }
    case "selection": {
      const quote = data.quote;
      if (typeof quote !== "string" || quote.length > MAX_QUOTE_LENGTH) return null;
      return {
        kind: "selection",
        quote,
        documentId: mounted.documentId,
        version: mounted.version,
      };
    }
    case "open-link": {
      const url = toOpenableUrl(data.url);
      return url === null ? null : { kind: "open-link", url };
    }
    case "choice": {
      const optionId = choiceText(data.optionId, MAX_CHOICE_ID_LENGTH);
      const optionName = choiceText(data.optionName, MAX_CHOICE_NAME_LENGTH);
      const caption = choiceText(data.caption, MAX_CHOICE_CAPTION_LENGTH);
      if (optionId === null || optionName === null || caption === null) return null;
      return {
        kind: "choice",
        optionId,
        optionName,
        caption,
        documentId: mounted.documentId,
        version: mounted.version,
      };
    }
    default:
      return null;
  }
}

/**
 * A sliding-window limiter: `allow()` is true at most `max` times in any
 * `windowMs`. Refused calls do not count.
 */
export function createRateLimiter(
  max: number,
  windowMs: number,
  now: () => number = () => Date.now(),
): { allow: () => boolean } {
  const stamps: number[] = [];
  return {
    allow() {
      const t = now();
      while (stamps.length > 0 && t - stamps[0] >= windowMs) stamps.shift();
      if (stamps.length >= max) return false;
      stamps.push(t);
      return true;
    },
  };
}

/** Messages of any kind accepted per frame per second. */
export const MESSAGES_PER_SECOND = 60;

/** Links opened per frame per window below. */
export const LINKS_PER_WINDOW = 1;
export const LINK_WINDOW_MS = 1000;

/**
 * Whether the app window has transient user activation, i.e. the user
 * clicked or typed somewhere in the app within the last moment. This is
 * coarse: it does not prove the gesture was on a link in the document, only
 * that a link posted with no recent gesture anywhere is refused. Per the
 * HTML spec a click inside the frame also activates the app window. Where
 * the API is missing, nothing is opened (fail closed).
 */
export function hasUserActivation(nav: Navigator | undefined): boolean {
  const activation = (nav as (Navigator & { userActivation?: { isActive: unknown } }) | undefined)
    ?.userActivation;
  return activation?.isActive === true;
}

/**
 * The gesture state for a Choose pick. Unlike a link, a pick is accepted
 * where the webview has no `navigator.userActivation` ("unsupported"): its
 * worst case is a visible pill the user can delete, and failing closed there
 * would make Choose silently do nothing.
 */
export function choiceActivation(nav: Navigator | undefined): "active" | "inactive" | "unsupported" {
  const activation = (nav as (Navigator & { userActivation?: { isActive: unknown } }) | undefined)
    ?.userActivation;
  if (activation === undefined || activation === null) return "unsupported";
  return activation.isActive === true ? "active" : "inactive";
}

/**
 * Whether a raw message is an attempt to open a link, valid or not. Every
 * attempt is charged to the link rate limit before any other check, so a
 * document cannot probe the checks with a flood of refused posts.
 */
export function isOpenLinkAttempt(data: unknown): boolean {
  return (
    typeof data === "object" &&
    data !== null &&
    (data as { kind?: unknown }).kind === "open-link"
  );
}

/**
 * Splits a normalised http(s) URL for display, so the host can be shown
 * emphasised: `prefix` is the scheme and `//`, `rest` the path, query and
 * fragment. Returns null for anything `toOpenableUrl` would not return.
 */
export function splitUrlForDisplay(
  href: string,
): { prefix: string; host: string; rest: string } | null {
  if (toOpenableUrl(href) !== href) return null;
  const url = new URL(href);
  const prefix = `${url.protocol}//`;
  if (!href.startsWith(prefix + url.host)) return null;
  return { prefix, host: url.host, rest: href.slice(prefix.length + url.host.length) };
}
