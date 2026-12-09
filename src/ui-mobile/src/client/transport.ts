import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

// The one seam between the client and the native side. The app uses
// `tauriTransport`; tests and screen work before the server items merge
// use `createMockHost` (./mockHost.ts), which implements the same thing.
//
// Everything crossing it is `unknown`: the client decodes replies and
// event payloads itself (./decode.ts), so a host that sends an unexpected
// shape is handled in one place instead of throwing inside a screen.

export type Unlisten = () => void;

export interface Transport {
  /** A Tauri command (`send_rpc`, `connect_saved`, ...). */
  invoke(command: string, args?: Record<string, unknown>): Promise<unknown>;
  /** A Tauri event. Resolves once the listener is installed. */
  listen(event: string, handler: (payload: unknown) => void): Promise<Unlisten>;
}

export const tauriTransport: Transport = {
  invoke: (command, args) => invoke<unknown>(command, args),
  listen: (event, handler) => listen<unknown>(event, (e) => handler(e.payload)),
};

/** Tells the client when the app comes back to the foreground. */
export interface Foreground {
  onForeground(handler: () => void): Unlisten;
}

// Tauri 2.10 reports no foreground event on iOS, so the webview's
// `visibilitychange` is the signal (B1's contract for `resume_connections`).
export const documentForeground: Foreground = {
  onForeground(handler) {
    if (typeof document === "undefined") return () => {};
    const onChange = () => {
      if (document.visibilityState === "visible") handler();
    };
    document.addEventListener("visibilitychange", onChange);
    return () => document.removeEventListener("visibilitychange", onChange);
  },
};
