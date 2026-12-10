import { roleAllows, type Role } from "./access";
import { parseCapabilities, type HostCapabilities } from "./capabilities";
import { RpcFailure, type RpcError } from "./errors";
import { InboxStore, rpcInboxSource, type InboxSource } from "./inbox";
import { createRpcClient, type RpcClient } from "./methods";
import { INBOX_FEATURE } from "./provisional";
import { createStore, type Store } from "./store";
import type { Transport } from "./transport";

// Everything the client keeps for one connection: its typed RPC client,
// what its host supports, this phone's role there, and its Inbox.

export type CapabilitiesState =
  /** Not asked yet. Nothing is supported. */
  | { status: "unknown" }
  /** Asking (again). `previous` keeps gating steady meanwhile. */
  | { status: "loading"; previous: HostCapabilities | null }
  | { status: "known"; capabilities: HostCapabilities }
  /** The host didn't answer (offline, refused): unknown until the next sync. */
  | { status: "failed"; error: RpcError; previous: HostCapabilities | null };

/**
 * Whether to show something: `checking` while the host's capabilities are
 * not known yet (show connecting, not an empty screen), then `supported` or
 * `unsupported`.
 */
export type FeatureGate = "checking" | "supported" | "unsupported";

export function currentCapabilities(state: CapabilitiesState): HostCapabilities | null {
  switch (state.status) {
    case "known":
      return state.capabilities;
    case "loading":
    case "failed":
      return state.previous;
    case "unknown":
      return null;
  }
}

export class ConnectionSession {
  readonly connectionId: string;
  readonly rpc: RpcClient;
  readonly capabilities: Store<CapabilitiesState> = createStore<CapabilitiesState>({
    status: "unknown",
  });
  /** The role a refusal revealed (see ./access.ts); `effectiveRole` prefers the host's own word. */
  readonly role: Store<Role | null> = createStore<Role | null>(null);
  readonly inbox: InboxStore;
  /**
   * How many times the client has synced this connection: the first
   * connect, each reconnect, and a retry after capabilities failed.
   * Screens holding their own data (a chat, a diff) refetch when it
   * changes; see `useLinkUps`.
   */
  readonly linkUps: Store<number> = createStore(0);

  /** Bumped each time the link comes up; a sync for an older one is dropped. */
  private upPeriod = 0;
  private syncing: Promise<void> | null = null;
  private refreshing: Promise<void> | null = null;
  /** Asked to refresh while one was under way: run once more after it. */
  private refreshAgain = false;

  constructor(
    transport: Transport,
    connectionId: string,
    inboxSource?: (rpc: RpcClient) => InboxSource,
    now?: () => number,
  ) {
    this.connectionId = connectionId;
    this.rpc = createRpcClient(transport, connectionId, (_method, error) => {
      if (error.kind !== "forbidden" || !error.actual) return;
      this.role.set(error.actual);
      // The host named a role other than the one its reply gave: the role
      // changed since. Ask again rather than trust either copy.
      const told = currentCapabilities(this.capabilities.get())?.role;
      if (told && told !== error.actual) void this.refreshCapabilities();
    });
    this.inbox = new InboxStore((inboxSource ?? ((rpc) => rpcInboxSource(rpc, connectionId)))(this.rpc), now);
  }

  /** Whether the host serves `feature`. False while unknown. */
  supports(feature: string): boolean {
    return currentCapabilities(this.capabilities.get())?.features.has(feature) ?? false;
  }

  /**
   * The role from `capabilities` when the host sends one (#1203), else the
   * one a refusal revealed (a host that predates the field).
   */
  effectiveRole(): Role | null {
    return currentCapabilities(this.capabilities.get())?.role ?? this.role.get();
  }

  /** `supports(feature)` and, when the role is known, the role may call `method`. */
  can(feature: string, method?: string): boolean {
    return (
      this.supports(feature) && (method === undefined || roleAllows(this.effectiveRole(), method))
    );
  }

  /** `can`, with "not known yet" told apart from "no". */
  gate(feature: string, method?: string): FeatureGate {
    if (currentCapabilities(this.capabilities.get()) === null) return "checking";
    return this.can(feature, method) ? "supported" : "unsupported";
  }

  get isSyncing(): boolean {
    return this.syncing !== null;
  }

  /** The link came up: fetch capabilities, then (if served) the Inbox. Once per up-period. */
  linkUp(): Promise<void> {
    this.upPeriod += 1;
    const period = this.upPeriod;
    this.linkUps.set(period);
    const run = this.sync(period).finally(() => {
      if (this.syncing === run) this.syncing = null;
    });
    this.syncing = run;
    return run;
  }

  /**
   * Ask `capabilities` again on a live link, because the role may have
   * changed (a relayed session's `relay-role-changed`, or a refusal naming
   * another role). Runs once capabilities are known, or after asking for
   * them failed (a retry), and never during a sync. One at a time: a
   * request while one is under way runs once more after it, so the last
   * change always gets an answer. It neither counts as a link-up nor
   * refetches the Inbox; gating stays on the current answer meanwhile and
   * if this fails.
   */
  refreshCapabilities(): Promise<void> {
    if (this.refreshing) {
      this.refreshAgain = true;
      return this.refreshing;
    }
    const status = this.capabilities.get().status;
    if (this.syncing || (status !== "known" && status !== "failed")) return Promise.resolve();
    this.refreshAgain = false;
    const period = this.upPeriod;
    const previous = currentCapabilities(this.capabilities.get());
    const phase = this.fetchCapabilities(previous).then((next) => {
      // A link-up since then owns the answer.
      if (period !== this.upPeriod || this.syncing || next.status !== "known") return;
      this.capabilities.set(next);
    });
    this.refreshing = phase;
    return phase.then(() => {
      this.refreshing = null;
      if (!this.refreshAgain) return;
      this.refreshAgain = false;
      return this.refreshCapabilities();
    });
  }

  private async sync(period: number): Promise<void> {
    const previous = currentCapabilities(this.capabilities.get());
    this.capabilities.set({ status: "loading", previous });
    const next = await this.fetchCapabilities(previous);
    if (period !== this.upPeriod) return;
    this.capabilities.set(next);
    if (next.status === "known" && this.supports(INBOX_FEATURE)) await this.inbox.refresh();
  }

  private async fetchCapabilities(previous: HostCapabilities | null): Promise<CapabilitiesState> {
    let next: CapabilitiesState;
    try {
      const result = await this.rpc.call("capabilities", {});
      const parsed = parseCapabilities({ ok: true, result });
      next = parsed.ok
        ? { status: "known", capabilities: parsed.capabilities }
        : { status: "failed", error: { kind: "server", message: parsed.error }, previous };
    } catch (raw) {
      const error: RpcError =
        raw instanceof RpcFailure ? raw.error : { kind: "server", message: String(raw) };
      // A legacy headless server answers "Unknown method: capabilities".
      const parsed = parseCapabilities({ ok: false, error: error.message });
      next = parsed.ok
        ? { status: "known", capabilities: parsed.capabilities }
        : { status: "failed", error, previous };
    }
    return next;
  }
}
