import { asRecord, num, str } from "./decode";
import { createStore, type Store } from "./store";

// Connection state from B1 (`src-mobile/src/link.rs`): the
// `connection-state` event, `connection_states()` and `connect_saved`'s
// `status`. Times are Unix ms. Only `connected` is live.

export const CONNECTION_STATE_EVENT = "connection-state";
export const CONNECTION_RESUMED_EVENT = "connection-resumed";

export type AuthFailureReason = "rejected" | "certificate_changed" | "credentials_missing";

export type LinkState =
  | { state: "connecting" }
  | { state: "connected" }
  | { state: "reconnecting"; attempt: number; next_retry_at: number }
  | { state: "offline"; since: number; attempt: number; next_retry_at: number }
  /** `reason` is `null` for a reason this build doesn't know. */
  | { state: "auth_failed"; reason: AuthFailureReason | null };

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

  /** The version each connection is at, to hand to `applySnapshot`. */
  mark(): Map<string, number> {
    return new Map(this.versions);
  }

  /**
   * Apply `connection_states()`, skipping any connection that an event has
   * changed since `mark` was taken. Returns the ids that came up.
   */
  applySnapshot(statuses: ConnectionStatus[], mark: Map<string, number>): string[] {
    const up: string[] = [];
    for (const s of statuses) {
      if ((this.versions.get(s.connection_id) ?? 0) !== (mark.get(s.connection_id) ?? 0)) continue;
      if (this.write(s)) up.push(s.connection_id);
    }
    return up;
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
