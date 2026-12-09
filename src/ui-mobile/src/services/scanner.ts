// QR scanner thin wrapper over the barcode-scanner Tauri plugin. The plugin's
// native half exists only on iOS and Android; its JS half loads anywhere. So
// "the module imported" says nothing about whether a camera is reachable:
// availability is asked of the native side, which answers on a phone and
// rejects on the desktop fallback build.
//
// The import below must stay a plain string literal. A `/* @vite-ignore */`
// comment next to it (the first version) made Vite leave the bare specifier in
// the bundle, where the webview could not resolve it, so the scanner always
// reported itself unavailable on a phone.

import type { PermissionState } from "@tauri-apps/plugin-barcode-scanner";

interface ScannerModule {
  scan: (opts: { formats: unknown[] }) => Promise<{ content: string }>;
  cancel: () => Promise<void>;
  checkPermissions: () => Promise<PermissionState>;
  requestPermissions: () => Promise<PermissionState>;
  openAppSettings: () => Promise<void>;
  Format: { QRCode: unknown };
}

/** Where the plugin comes from; tests replace it. */
export type ScannerLoader = () => Promise<ScannerModule>;

const defaultLoader: ScannerLoader = () =>
  import("@tauri-apps/plugin-barcode-scanner") as Promise<ScannerModule>;

let loader: ScannerLoader = defaultLoader;
let modulePromise: Promise<ScannerModule | null> | null = null;

/** Swap the plugin loader (tests) or restore the real one. Clears the memo. */
export function setScannerLoader(next: ScannerLoader | null): void {
  loader = next ?? defaultLoader;
  modulePromise = null;
}

function loadScannerModule(): Promise<ScannerModule | null> {
  modulePromise ??= loader().then(
    (mod) => mod,
    () => null,
  );
  return modulePromise;
}

export type ScanOutcome =
  | { ok: true; content: string }
  | {
      ok: false;
      /** `unavailable`: no camera plugin here. `denied`: the user refused the camera.
       *  `cancelled`: scanning ended with no code. `failed`: the plugin errored. */
      reason: "unavailable" | "denied" | "cancelled" | "failed";
    };

/**
 * Whether this build can scan: the plugin loads and its native half answers.
 * Asking the native side for the permission state does not show a prompt.
 */
export async function isScannerAvailable(): Promise<boolean> {
  const mod = await loadScannerModule();
  if (!mod) return false;
  try {
    await mod.checkPermissions();
    return true;
  } catch {
    return false;
  }
}

/** Ask for the camera if needed, then scan one QR code. */
export async function scanQr(): Promise<ScanOutcome> {
  const mod = await loadScannerModule();
  if (!mod) return { ok: false, reason: "unavailable" };
  try {
    let permission = await mod.checkPermissions();
    if (permission === "prompt" || permission === "prompt-with-rationale") {
      permission = await mod.requestPermissions();
    }
    if (permission !== "granted") return { ok: false, reason: "denied" };
  } catch {
    return { ok: false, reason: "unavailable" };
  }
  try {
    // QR only: accepting more formats would let someone pair a Claudette
    // server by scanning a barcode on a soup can.
    const result = await mod.scan({ formats: [mod.Format.QRCode] });
    return result?.content ? { ok: true, content: result.content } : { ok: false, reason: "cancelled" };
  } catch {
    return { ok: false, reason: "failed" };
  }
}

/** Open the app's page in Settings, for a camera permission that was refused. */
export async function openCameraSettings(): Promise<void> {
  const mod = await loadScannerModule();
  await mod?.openAppSettings().catch(() => undefined);
}
