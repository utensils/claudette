import { RELAY_ROLE_CHANGED_EVENT } from "./capabilities";
import { asRecord, num, str } from "./decode";
import {
  CONNECTION_RESUMED_EVENT,
  CONNECTION_STATE_EVENT,
  ConnectionStore,
  eventConnectionId,
  parseConnectionStatus,
  relayConnectionId,
  relayDeviceId,
  type ConnectionStatus,
} from "./connection";
import { RpcFailure, toRpcError } from "./errors";
import type { InboxSource } from "./inbox";
import type { RpcClient } from "./methods";
import { INBOX_CHANGED_EVENT, INBOX_FEATURE } from "./provisional";
import { ConnectionSession } from "./session";
import { createStore, type Store } from "./store";
import {
  documentForeground,
  tauriTransport,
  type Foreground,
  type Transport,
  type Unlisten,
} from "./transport";

// The front end's one client. It listens to B1's connection events, the
// Inbox change event and the app coming to the foreground, and keeps each
// connection's capabilities and Inbox fresh:
//
// - the link comes up (first connect, `connection-state: connected` after
//   anything else, or `connection-resumed` if that came first): fetch
//   capabilities, then the Inbox. Once per up-period, so B1's
//   `connected` + `connection-resumed` pair syncs once.
// - the Inbox change event: refetch the Inbox (bursts are debounced and
//   coalesced).
// - a relayed session's role change: ask `capabilities` again (the reply
//   carries the role, #1203).
// - foreground: `resume_connections()`, read every state again (an event
//   can be missed while suspended, and a relayed session that ended sends no
//   other), and refetch the Inbox of each connected connection (joining a
//   fetch already under way).
//
// Relayed sessions report their state like direct ones, but nothing
// reconnects them: `ended` stands until the user connects again or leaves.
//
// Events it doesn't know, and payloads it can't read, are ignored.

export interface MobileClientOptions {
  transport?: Transport;
  foreground?: Foreground;
  /** Replace the Inbox's data source (A1's RPC by default), e.g. with a fake. */
  inboxSource?: (rpc: RpcClient) => InboxSource;
  now?: () => number;
  /** Debounce for Inbox change events, in ms. */
  changeDebounceMs?: number;
}

/** `relay_connect`'s reply: the open session's connection id and the machine's name. */
export interface RelayedConnection {
  id: string;
  name: string;
}

/** `connect_saved`'s reply: the saved server and its state once the call settled. */
export interface ConnectResult {
  id: string;
  name: string;
  host: string;
  port: number;
  created_at: string;
  /** Only `state === "connected"` is live. `null` if the native side sent none. */
  status: ConnectionStatus | null;
}

export class MobileClient {
  readonly connections = new ConnectionStore();
  /** Relayed connections being opened now, by connection id. */
  readonly opening: Store<Readonly<Record<string, Promise<RelayedConnection>>>> = createStore({});
  private readonly transport: Transport;
  private readonly foreground: Foreground;
  private readonly inboxSource?: (rpc: RpcClient) => InboxSource;
  private readonly now?: () => number;
  private readonly changeDebounceMs: number;
  private readonly sessions = new Map<string, ConnectionSession>();
  private readonly changeTimers = new Map<string, ReturnType<typeof setTimeout>>();
  /** Connections whose `connected` already synced for the `connection-resumed` that follows. */
  private readonly expectResumed = new Set<string>();
  private unlisteners: Unlisten[] = [];
  private started: Promise<void> | null = null;
  /** Bumped by `stop`, so a `start` still installing its listeners removes them. */
  private runs = 0;

  constructor(options: MobileClientOptions = {}) {
    this.transport = options.transport ?? tauriTransport;
    this.foreground = options.foreground ?? documentForeground;
    this.inboxSource = options.inboxSource;
    this.now = options.now;
    this.changeDebounceMs = options.changeDebounceMs ?? 150;
  }

  /** Listen, then read the state of every connection. Idempotent. */
  start(): Promise<void> {
    if (!this.started) {
      const run = this.listenAndLoad(this.runs);
      this.started = run;
      // A failed start can be retried.
      run.catch(() => {
        if (this.started === run) this.started = null;
      });
    }
    return this.started;
  }

  stop(): void {
    this.runs += 1;
    for (const u of this.unlisteners) u();
    this.unlisteners = [];
    for (const t of this.changeTimers.values()) clearTimeout(t);
    this.changeTimers.clear();
    this.started = null;
  }

  /** The session for `connectionId`, created on first use. */
  session(connectionId: string): ConnectionSession {
    let s = this.sessions.get(connectionId);
    if (!s) {
      s = new ConnectionSession(this.transport, connectionId, this.inboxSource, this.now);
      this.sessions.set(connectionId, s);
    }
    return s;
  }

  /**
   * A Tauri command that is not an RPC (saved connections, pairing, the relay
   * status). Screens go through here, not `invoke`, so the mock host can
   * stand in for the native side. Rejects with whatever the command rejected with.
   */
  command<T = unknown>(name: string, args?: Record<string, unknown>): Promise<T> {
    return this.transport.invoke(name, args) as Promise<T>;
  }

  /** A Tauri event (the chat's agent stream, permission prompts). Resolves once installed. */
  listen(event: string, handler: (payload: unknown) => void): Promise<Unlisten> {
    return this.transport.listen(event, handler);
  }

  /** `connect_saved`, then sync if the link is up. Rejects with `RpcFailure`. */
  async connect(id: string): Promise<ConnectResult> {
    // The reply's status is read before the reply travels back; a
    // `connection-state` event that arrives first is newer.
    const mark = this.connections.mark();
    let raw: unknown;
    try {
      raw = await this.transport.invoke("connect_saved", { id });
    } catch (e) {
      throw new RpcFailure(toRpcError(e));
    }
    const o = asRecord(raw) ?? {};
    const status = parseConnectionStatus(o.status);
    if (status && this.connections.unchangedSince(status.connection_id, mark)) {
      this.applyStatus(status);
    }
    this.ensureSynced(id);
    return {
      id: str(o, "id") ?? id,
      name: str(o, "name") ?? "",
      host: str(o, "host") ?? "",
      port: num(o, "port") ?? 0,
      created_at: str(o, "created_at") ?? "",
      status,
    };
  }

  /**
   * `relay_connect`: open a relayed session to a machine of the account.
   * That it is connected is the native side's to say (`connection-state`):
   * the session may be over before this reply arrives. Asking again while
   * one is opening joins it. Rejects with whatever the command rejected
   * with, also when the user left (`disconnect`) meanwhile.
   */
  connectRelayed(deviceId: string): Promise<RelayedConnection> {
    const id = relayConnectionId(deviceId);
    const under = this.opening.get()[id];
    if (under) return under;
    const run: Promise<RelayedConnection> = this.openRelayed(deviceId).finally(() => {
      if (this.opening.get()[id] === run) this.dropOpening(id);
    });
    this.opening.update((all) => ({ ...all, [id]: run }));
    return run;
  }

  private dropOpening(id: string): void {
    this.opening.update((all) => {
      if (!(id in all)) return all;
      const next = { ...all };
      delete next[id];
      return next;
    });
  }

  private async openRelayed(deviceId: string): Promise<RelayedConnection> {
    const o = asRecord(await this.transport.invoke("relay_connect", { deviceId })) ?? {};
    const id = str(o, "id") ?? "";
    this.ensureSynced(id);
    return { id, name: str(o, "name") ?? "" };
  }

  /** Drop every relayed connection: the relay was turned off or removed. */
  removeRelayed(): void {
    for (const id of new Set([...this.sessions.keys(), ...Object.keys(this.connections.store.get()), ...Object.keys(this.opening.get())])) {
      if (relayDeviceId(id) !== null) this.remove(id);
    }
  }

  /** Drop a connection that was disconnected or forgotten. */
  remove(connectionId: string): void {
    this.sessions.get(connectionId)?.inbox.reset();
    this.sessions.delete(connectionId);
    this.connections.remove(connectionId);
    this.dropOpening(connectionId);
    this.expectResumed.delete(connectionId);
    const t = this.changeTimers.get(connectionId);
    if (t) clearTimeout(t);
    this.changeTimers.delete(connectionId);
  }

  /** The app came to the foreground. Called by the `Foreground` source; public for tests. */
  resume(): void {
    this.transport.invoke("resume_connections").catch(() => {});
    // Only what is in use here: a connection just removed may still be listed.
    void this.loadStates(this.runs, (id) => this.sessions.has(id));
    for (const [id, s] of this.sessions) {
      if (!this.connections.isConnected(id) || s.isSyncing) continue;
      if (s.capabilities.get().status !== "known") s.linkUp();
      else if (s.supports(INBOX_FEATURE)) void s.inbox.refreshOrJoin();
    }
  }

  private async listenAndLoad(run: number): Promise<void> {
    // Listen first, so nothing that happens while the snapshot loads is missed.
    const settled = await Promise.allSettled([
      this.transport.listen(CONNECTION_STATE_EVENT, (p) => {
        const status = parseConnectionStatus(p);
        if (status) this.applyStatus(status);
      }),
      this.transport.listen(CONNECTION_RESUMED_EVENT, (p) => {
        const id = eventConnectionId(p);
        if (id) this.onResumed(id);
      }),
      this.transport.listen(INBOX_CHANGED_EVENT, (p) => {
        const id = eventConnectionId(p);
        if (id) this.onInboxChanged(id);
      }),
      this.transport.listen(RELAY_ROLE_CHANGED_EVENT, (p) => {
        const id = eventConnectionId(p);
        if (id) void this.sessions.get(id)?.refreshCapabilities();
      }),
    ]);
    const unlisteners = settled.flatMap((r) => (r.status === "fulfilled" ? [r.value] : []));
    const failed = settled.find((r) => r.status === "rejected");
    if (failed || run !== this.runs) {
      // A listener failed, or `stop` ran while they were being installed.
      for (const u of unlisteners) u();
      if (failed) throw failed.reason;
      return;
    }
    this.unlisteners = [...unlisteners, this.foreground.onForeground(() => this.resume())];
    await this.loadStates(run);
  }

  /** Read the state of every connection, for what no event said. */
  private async loadStates(run: number, wanted: (id: string) => boolean = () => true): Promise<void> {
    const mark = this.connections.mark();
    let raw: unknown;
    try {
      raw = await this.transport.invoke("connection_states");
    } catch {
      return; // No states to read; events will fill them in.
    }
    const statuses = (Array.isArray(raw) ? raw : [])
      .map(parseConnectionStatus)
      .filter((s): s is ConnectionStatus => s !== null);
    if (run !== this.runs) return;
    for (const s of statuses) {
      const id = s.connection_id;
      if (wanted(id) && this.connections.unchangedSince(id, mark)) this.applyStatus(s);
    }
  }

  // B1 reports `reconnecting` or `offline` between a lost link and the next
  // `connected`, and follows that `connected` with `connection-resumed`
  // (`Supervisor::run` in src-mobile/src/link.rs). So a `connected` after
  // either of those syncs and expects one `connection-resumed`, which is
  // then skipped. A `connection-resumed` nobody expected (the webview
  // missed the state events while suspended, or they came the other way
  // round) syncs.
  private applyStatus(status: ConnectionStatus): void {
    const id = status.connection_id;
    const prev = this.connections.get(id)?.state;
    if (this.connections.apply(status)) {
      if (prev === "reconnecting" || prev === "offline") this.expectResumed.add(id);
      this.session(id).linkUp();
    } else if (status.state !== "connected") {
      this.expectResumed.delete(id);
    }
  }

  private onResumed(id: string): void {
    if (this.expectResumed.delete(id)) return;
    this.connections.markResumed(id);
    this.session(id).linkUp();
  }

  /** Sync a connected connection whose capabilities aren't known (first connect, or a failed ask). */
  private ensureSynced(id: string): void {
    if (!this.connections.isConnected(id)) return;
    const s = this.session(id);
    const status = s.capabilities.get().status;
    if (!s.isSyncing && (status === "unknown" || status === "failed")) s.linkUp();
  }

  private onInboxChanged(id: string): void {
    const s = this.sessions.get(id);
    if (!s) return;
    const prev = this.changeTimers.get(id);
    if (prev) clearTimeout(prev);
    this.changeTimers.set(
      id,
      setTimeout(() => {
        this.changeTimers.delete(id);
        // While a sync is still asking for capabilities, it fetches the
        // Inbox afterwards anyway; once they are known, `refresh` queues a
        // fetch after any under way.
        if (
          this.connections.isConnected(id) &&
          s.capabilities.get().status === "known" &&
          s.supports(INBOX_FEATURE)
        ) {
          void s.inbox.refresh();
        }
      }, this.changeDebounceMs),
    );
  }
}

let shared: MobileClient | null = null;

/** The app's client over Tauri. Started on first use. */
export function getMobileClient(): MobileClient {
  if (!shared) {
    shared = new MobileClient();
    void shared.start();
  }
  return shared;
}
