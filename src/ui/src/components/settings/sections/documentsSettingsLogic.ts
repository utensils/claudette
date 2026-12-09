import type { DocumentsUnavailableReason } from "../../../services/tauri";

/** The core's rule (`documents::settings::is_valid_host`): `^[a-z0-9.-]+\.[a-z]{2,}$`. */
const HOST_RE = /^[a-z0-9.-]+\.[a-z]{2,}$/;

export type HostCheck =
  | { ok: true; host: string }
  | { ok: false; error: "empty" | "invalid" | "duplicate" };

/**
 * Pre-validate a typed host for UX. The core validates again on save and is
 * the authority; this only avoids a round trip. A scheme, port, path or
 * uppercase letter is invalid, not silently stripped: what the user sees is
 * what gets saved. Surrounding whitespace is trimmed.
 */
export function checkCdnHost(input: string, existing: readonly string[]): HostCheck {
  const host = input.trim();
  if (host === "") return { ok: false, error: "empty" };
  if (!HOST_RE.test(host)) return { ok: false, error: "invalid" };
  if (existing.includes(host)) return { ok: false, error: "duplicate" };
  return { ok: true, host };
}

/** `settings` key for the one-line reason documents are unavailable. */
export function unavailableReasonKey(
  reason: DocumentsUnavailableReason | null,
): "documents_unavailable_webview" | "documents_unavailable_platform" {
  return reason === "webview_hardening"
    ? "documents_unavailable_webview"
    : "documents_unavailable_platform";
}
