import type { MobileClient, Unlisten } from "../client";
import { asRecord, str } from "../client/decode";
import type { ActiveConnection } from "../types";

// Push wake-ups through the relay (#1132, relay/PROTOCOL.md §13). The push
// carries no content: on a wake the phone reopens the machine it used last
// and fetches, like any connect. The platform side (asking iOS or Android
// for notification permission and a push token, and calling
// `handlePushWake` when a wake arrives) is native and not built yet; these
// are the calls it makes. Ask for permission only when the user turns
// wake-ups on, never at launch. They go through the client, so the mock host
// can stand in for Rust.

export type PushPlatform = "apns" | "fcm";

export interface PushToken {
  platform: PushPlatform;
  token: string;
  // APNs only.
  environment?: "production" | "sandbox";
}

/** Emitted after a wake reopened a machine; the payload is its `ActiveConnection`. */
export const RELAY_WOKEN_EVENT = "relay-woken";

/** Register this phone's push token with the relay. User action only. */
export function enablePushWakeups(client: MobileClient, push: PushToken): Promise<void> {
  return client.command("relay_push_enable", {
    platform: push.platform,
    token: push.token,
    environment: push.environment ?? null,
  });
}

/** Stop waking this phone. */
export function disablePushWakeups(client: MobileClient): Promise<void> {
  return client.command("relay_push_disable");
}

/** A wake arrived: reconnect and reopen the last machine, if online. */
export function handlePushWake(client: MobileClient): Promise<ActiveConnection | null> {
  return client.command<ActiveConnection | null>("relay_push_wake");
}

/** Listen for {@link RELAY_WOKEN_EVENT}. */
export function onRelayWoken(
  client: MobileClient,
  handler: (connection: ActiveConnection) => void,
): Promise<Unlisten> {
  return client.listen(RELAY_WOKEN_EVENT, (raw) => {
    const payload = asRecord(raw);
    const id = payload && str(payload, "id");
    if (payload && id) handler({ id, name: str(payload, "name") ?? "" });
  });
}
