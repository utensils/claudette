import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { ActiveConnection } from "../types";

// Push wake-ups through the relay (#1132, relay/PROTOCOL.md §13). The push
// carries no content: on a wake the phone reopens the machine it used last
// and fetches, like any connect. The platform side (asking iOS or Android
// for notification permission and a push token, and calling
// `handlePushWake` when a wake arrives) is native and not built yet; these
// are the calls it makes. Ask for permission only when the user turns
// wake-ups on, never at launch.

export type PushPlatform = "apns" | "fcm";

export interface PushToken {
  platform: PushPlatform;
  token: string;
  // APNs only.
  environment?: "production" | "sandbox";
}

/** Register this phone's push token with the relay. User action only. */
export function enablePushWakeups(push: PushToken): Promise<void> {
  return invoke("relay_push_enable", {
    platform: push.platform,
    token: push.token,
    environment: push.environment ?? null,
  });
}

/** Stop waking this phone. */
export function disablePushWakeups(): Promise<void> {
  return invoke("relay_push_disable");
}

/** A wake arrived: reconnect and reopen the last machine, if online. */
export function handlePushWake(): Promise<ActiveConnection | null> {
  return invoke<ActiveConnection | null>("relay_push_wake");
}

/** Emitted after a wake reopened a machine. */
export function onRelayWoken(
  handler: (connection: ActiveConnection) => void,
): Promise<UnlistenFn> {
  return listen<ActiveConnection>("relay-woken", (event) =>
    handler(event.payload),
  );
}
