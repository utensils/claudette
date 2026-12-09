import { MobileClient } from "../client";
import { MOCK_SAVED } from "../client/mockHost";
import { fixtureHost } from "./fixtures";

/**
 * A client over the mock host, for `?mock=...` in a dev build. Query:
 * `mock=desktop|legacy-desktop`, `link=connected|down|connecting|reconnecting|offline|auth_failed`,
 * `empty=1` (nothing waiting), `role=viewer|collaborator|approver`, `relay=devices`. Dev builds only; `main.tsx` imports this dynamically.
 */
export async function createDevClient(params: URLSearchParams): Promise<MobileClient> {
  const profile = params.get("mock") === "legacy-desktop" ? "legacy-desktop" : "desktop";
  const host = fixtureHost({ profile, empty: params.has("empty"), role: params.get("role") ?? undefined });
  if (params.get("relay") === "devices") {
    host.relay = { supported: true, unsupported_reason: null, relay_url: "https://relay.example.com", enrolled: true, turned_off: false, removed: null, store_name: "the iOS Keychain" };
    host.relayDevices = [
      { device_id: "d1", name: "Studio", kind: "desktop", fingerprint: "ab:cd", is_self: false, online: { connectable: true, app_version: "0.31.0" } },
      { device_id: "d2", name: "MacBook", kind: "desktop", fingerprint: "12:34", is_self: false, online: null },
    ];
  }
  host.setSaved([...MOCK_SAVED, { ...MOCK_SAVED[0], id: "saved-2", name: "MacBook", host: "192.168.1.31" }]);
  const client = new MobileClient({ transport: host, foreground: host.foreground });
  await client.start();
  const link = params.get("link") ?? "connected";
  const id = "saved-1";
  if (link === "connected" || link === "offline" || link === "reconnecting") {
    await client.connect(id);
    await new Promise((r) => setTimeout(r, 50));
    if (link === "offline") host.setState(id, { state: "offline", since: Date.now() - 180_000, attempt: 3, next_retry_at: Date.now() + 30_000 }, Date.now() - 180_000);
    if (link === "reconnecting") host.setState(id, { state: "reconnecting", attempt: 2, next_retry_at: Date.now() + 5_000 }, Date.now() - 60_000);
  } else if (link === "down") {
    // Never connected: what a chat opened while the machine is unreachable sees.
    host.setState(id, { state: "offline", since: Date.now() - 60_000, attempt: 2, next_retry_at: Date.now() + 30_000 });
  } else if (link === "connecting") {
    host.setState(id, { state: "connecting" });
  } else if (link === "auth_failed") {
    host.setState(id, { state: "auth_failed", reason: "rejected" });
  }
  // The second saved machine, unreachable.
  host.setState("saved-2", { state: "offline", since: Date.now() - 3 * 3_600_000, attempt: 5, next_retry_at: Date.now() + 60_000 }, Date.now() - 3 * 3_600_000);
  return client;
}
