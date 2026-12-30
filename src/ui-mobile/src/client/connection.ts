import { asRecord, num, str } from "./decode";
import { createStore, type Store } from "./store";

// Connection state from B1 (`src-mobile/src/link.rs`, and `relay_link.rs`
// for relayed sessions): the `connection-state` event,
// `connection_states()` and `connect_saved`'s `status`. Times are Unix ms.
// Only `connected` is live.

export const CONNECTION_STATE_EVENT = "connection-state";
export const CONNECTION_RESUMED_EVENT = "connection-resumed";

export type AuthFailureReason = "rejected" | "certificate_changed" | "credentials_missing";

/**
 * Why a relayed session is over (`SessionEnd` in relay_link.rs). All but
 * `connection_lost` are the other side's word (relay/PROTOCOL.md §11.5):
 * show them, never act on them.
 */
export type SessionEndReason =
  | "device_revoked"
  | "access_revoked"
  | "device_log_rollback"
  | "device_log_unavailable"
  | "ended_by_host"
  | "connection_lost";

export type LinkState =
  | { state: "connecting" }
  | { state: "connected" }
  | { state: "reconnecting"; attempt: number; next_retry_at: number }
  | { state: "offline"; since: number; attempt: number; next_retry_at: number }
  /** `reason` is `null` for a reason this build doesn't know. */
  | { state: "auth_failed"; reason: AuthFailureReason | null }
  /** A relayed session is over and nothing retries. `reason` is `null` for a reason nobody here knows. */
  | { state: "ended"; reason: SessionEndReason | null };

/** `ConnectionStatus`: the link state flattened beside the id. */
export type ConnectionStatus = LinkState & {
  connection_id: string;
  /** When data last arrived. */
  last_data_at: number | null;
};

const AUTH_REASONS: readonly AuthFailureReason[] = [
  "rejected",
  "certificate_changed",
  "credentials_missing",
];

const END_REASONS: readonly SessionEndReason[] = [
  "device_revoked",
  "access_revoked",
  "device_log_rollback",
  "device_log_unavailable",
  "ended_by_host",
  "connection_lost",
];

const RELAY_ID_PREFIX = "relay:";

/** The connection id of a relayed session to `deviceId`. */
export function relayConnectionId(deviceId: string): string {
  return `${RELAY_ID_PREFIX}${deviceId}`;
}

/** The device a relayed session's connection id names, or `null` for a direct pairing's id. */
export function relayDeviceId(connectionId: string): string | null {
  return connectionId.startsWith(RELAY_ID_PREFIX) ? connectionId.slice(RELAY_ID_PREFIX.length) : null;
}

/** Read a `ConnectionStatus`. `null` (ignored) if it has no id or a state this build doesn't know. */
export function parseConnectionStatus(raw: unknown): ConnectionStatus | null {
  const o = asRecord(raw);
  const id = o && str(o, "connection_id");
  if (!o || !id) return null;
  const last_data_at = num(o, "last_data_at");
  const common = { connection_id: id, last_data_at };
  switch (str(o, "state")) {
    case "connecting":
      return { ...common, state: "connecting" };
    case "connected":
      return { ...common, state: "connected" };
    case "reconnecting":
      return {
        ...common,
        state: "reconnecting",
        attempt: num(o, "attempt") ?? 0,
        next_retry_at: num(o, "next_retry_at") ?? 0,
      };
    case "offline":
      return {
        ...common,
        state: "offline",
        since: num(o, "since") ?? 0,
        attempt: num(o, "attempt") ?? 0,
        next_retry_at: num(o, "next_retry_at") ?? 0,
      };
    case "auth_failed": {
      const reason = str(o, "reason");
      return {
        ...common,
        state: "auth_failed",
        reason: AUTH_REASONS.find((r) => r === reason) ?? null,
      };
    }
    case "ended": {
      const reason = str(o, "reason");
      return { ...common, state: "ended", reason: END_REASONS.find((r) => r === reason) ?? null };
    }
    default:
      return null;
  }
}

/** `{connection_id}` of `connection-resumed` (and every forwarded server event). */
export function eventConnectionId(raw: unknown): string | null {
  const o = asRecord(raw);
  return (o && str(o, "connection_id")) || null;
}

export type ConnectionsState = Readonly<Record<string, ConnectionStatus>>;

/**
 * The state of every connection the client has heard of. `apply` returns
 * whether the connection just came up (was not `connected`, now is), which
 * is what starts a sync.
 */
export class ConnectionStore {
  readonly store: Store<ConnectionsState> = createStore<ConnectionsState>({});
  /** Bumped per connection on each applied event, so an older snapshot can't overwrite it. */
  private versions = new Map<string, number>();

  get(id: string): ConnectionStatus | undefined {
    return this.store.get()[id];
  }

  isConnected(id: string): boolean {
    return this.get(id)?.state === "connected";
  }

  apply(status: ConnectionStatus): boolean {
    this.versions.set(status.connection_id, (this.versions.get(status.connection_id) ?? 0) + 1);
    return this.write(status);
  }

  /**
   * The version each connection is at. Take it before a command whose reply
   * carries a state (`connection_states()`, `connect_saved`): events travel
   * on another channel and may arrive first.
   */
  mark(): Map<string, number> {
    return new Map(this.versions);
  }

  /** Whether no state for `id` was applied since `mark` was taken; if one was, a reply read before it is stale. */
  unchangedSince(id: string, mark: Map<string, number>): boolean {
    return (this.versions.get(id) ?? 0) === (mark.get(id) ?? 0);
  }

  /**
   * `connection-resumed`: the link is connected again. Returns whether this
   * is news (no `connected` state was seen first).
   */
  markResumed(id: string): boolean {
    const prev = this.get(id);
    if (prev?.state === "connected") return false;
    return this.apply({
      connection_id: id,
      state: "connected",
      last_data_at: prev?.last_data_at ?? null,
    });
  }

  remove(id: string): void {
    this.versions.delete(id);
    this.store.update((all) => {
      if (!(id in all)) return all;
      const next = { ...all };
      delete next[id];
      return next;
    });
  }

  private write(status: ConnectionStatus): boolean {
    const wasConnected = this.isConnected(status.connection_id);
    this.store.update((all) => ({ ...all, [status.connection_id]: status }));
    return !wasConnected && status.state === "connected";
  }
}
