import { BASELINE_FEATURES, LEGACY_UNKNOWN_METHOD, RELAY_ROLE_CHANGED_EVENT } from "./capabilities";
import {
  CONNECTION_RESUMED_EVENT,
  CONNECTION_STATE_EVENT,
  type ConnectionStatus,
  type LinkState,
} from "./connection";
import { asRecord, str, type Json } from "./decode";
import { FACTORIES_FEATURE, FACTORY_UPDATED_EVENT } from "./factories";
import { FactoryFixture } from "./factoryFixtures";
import type { MethodName } from "./methods";
import {
  CHANGES_FEATURE,
  INBOX_CHANGED_EVENT,
  INBOX_FEATURE,
  INBOX_METHOD,
  USAGE_FEATURE,
} from "./provisional";
import type { Transport, Unlisten } from "./transport";

// A fake native side and host for tests and for screen work before the
// server items merge. It answers the Tauri commands the client sends
// (`send_rpc`, `connect_saved`, `connection_states`,
// `resume_connections`) with canned replies, plays B1's connection events
// and the Inbox change event, and can hold replies to release them in any
// order.
//
//   const host = new MockHost({ profile: "desktop" });
//   host.setInbox({ needs_you: [wireQuestion({ tool_use_id: "t1" })], running: [] });
//   const client = new MobileClient({ transport: host, foreground: host.foreground });

/** Which host to play. The legacy ones answer `capabilities` the two old ways. */
export type HostProfile = "desktop" | "server" | "legacy-desktop" | "legacy-server";

export type RpcHandler = (params: Json, connectionId: string) => unknown;

export interface MockHostOptions {
  profile?: HostProfile;
  /** Override the advertised features (desktop and server profiles). */
  features?: string[];
  /**
   * The phone's role, sent in `capabilities` as a #1203 host does (desktop
   * and server profiles). Unset: no `role` key, as a host before #1203.
   */
  role?: string;
}

export interface HeldCall {
  method: string;
  params: Json;
  resolve(value: unknown): void;
  reject(error: unknown): void;
}

/** A `SavedConnection` as the native side sends it (no token or fingerprint a screen needs). */
export interface SavedConnectionWire {
  id: string;
  name: string;
  host: string;
  port: number;
  session_token: string;
  fingerprint: string;
  created_at: string;
}

export const MOCK_SAVED: SavedConnectionWire[] = [
  {
    id: "saved-1",
    name: "Studio",
    host: "192.168.1.20",
    port: 7683,
    session_token: "x",
    fingerprint: "aa:bb",
    created_at: "2026-12-01T00:00:00Z",
  },
];

export interface InboxWire {
  needs_you: Json[];
  running: Json[];
  summary?: Json;
}

/** What the mock desktop advertises. */
export const DESKTOP_FEATURES = [
  ...BASELINE_FEATURES,
  INBOX_FEATURE,
  ...Object.values(CHANGES_FEATURE),
  ...Object.values(USAGE_FEATURE),
  FACTORIES_FEATURE,
].sort();
// The headless server serves commits and churn, not pull requests.
const SERVER_FEATURES = [
  ...BASELINE_FEATURES,
  INBOX_FEATURE,
  CHANGES_FEATURE.commits,
  CHANGES_FEATURE.churn,
  USAGE_FEATURE.usageSummary,
  USAGE_FEATURE.usageByModel,
].sort();

function emptyRange(): Json {
  return {
    cost_usd: 0,
    sessions: 0,
    success_rate: 0,
    input_tokens: 0,
    output_tokens: 0,
    cache_hit_rate: 0,
    by_model: [],
  };
}

let nextToolUse = 1;

export function wireQuestion(fields: Json = {}): Json {
  return {
    kind: "question",
    workspace_id: "ws-1",
    workspace_name: "fix-login",
    repository_name: "claudette",
    chat_session_id: "chat-1",
    tool_use_id: `tool-${nextToolUse++}`,
    waiting_since: Date.parse("2026-12-09T10:00:00Z"),
    questions: [
      {
        question: "Which database should the tests use?",
        header: "Database",
        options: [
          { label: "SQLite", description: "In memory" },
          { label: "Postgres", description: null },
        ],
        multi_select: false,
      },
    ],
    ...fields,
  };
}

export function wirePlan(fields: Json = {}): Json {
  return {
    kind: "plan",
    workspace_id: "ws-1",
    chat_session_id: "chat-2",
    tool_use_id: `tool-${nextToolUse++}`,
    plan_file_path: "/home/me/.claude/plans/refactor.md",
    step_count: 4,
    ...fields,
  };
}

export function wirePermission(fields: Json = {}): Json {
  return {
    kind: "permission",
    workspace_id: "ws-2",
    chat_session_id: "chat-3",
    tool_use_id: `tool-${nextToolUse++}`,
    tool_name: "Bash",
    target: "rm -rf target",
    ...fields,
  };
}

export function wireRunning(fields: Json = {}): Json {
  return {
    workspace_id: "ws-1",
    chat_session_id: "chat-9",
    chat_session_name: "Refactor the parser",
    started_at: Date.parse("2026-12-09T09:30:00Z"),
    latest_tool: { name: "Edit", target: "src/parser.rs" },
    ...fields,
  };
}

function capabilitiesReply(profile: HostProfile, features?: string[], role?: string): RpcHandler {
  return () => {
    switch (profile) {
      case "legacy-server":
        throw LEGACY_UNKNOWN_METHOD;
      case "legacy-desktop":
        return { protocol: "claudette-ipc", version: 1, app_version: "0.30.0", methods: ["capabilities"] };
      case "desktop":
      case "server":
        return {
          protocol: profile === "desktop" ? "claudette-ipc" : "claudette-ws",
          version: 1,
          app_version: "0.31.0",
          methods: ["capabilities"],
          remote_protocol: 1,
          host_kind: profile,
          features: features ?? (profile === "desktop" ? DESKTOP_FEATURES : SERVER_FEATURES),
          ...(role === undefined ? {} : { role }),
        };
    }
  };
}

/** `classify_scan`: a pairing string, a relay enrolment link, or neither. */
function classifyScan(content: string): "pairing" | "relay_enrolment" | "unknown" {
  if (/^claudette:\/\//.test(content)) return "pairing";
  return /^https:\/\/\S+\/enrol/.test(content) ? "relay_enrolment" : "unknown";
}

export class MockHost implements Transport {
  /** Every command invoked, in order. */
  readonly calls: { command: string; args: Json }[] = [];
  private readonly handlers = new Map<string, RpcHandler>();
  private readonly listeners = new Map<string, Set<(payload: unknown) => void>>();
  private readonly states = new Map<string, ConnectionStatus>();
  private readonly held = new Map<string, HeldCall[]>();
  private readonly heldCommands = new Map<string, (() => void)[]>();
  private foregroundHandlers = new Set<() => void>();
  private inbox: InboxWire = { needs_you: [], running: [] };
  /** What `list_saved_connections` returns; see `setSaved`. */
  private saved: SavedConnectionWire[] = [];
  /** What `relay_status` returns. */
  relay: Json = {
    supported: true,
    unsupported_reason: null,
    relay_url: null,
    enrolled: false,
    turned_off: false,
    removed: null,
    store_name: "the iOS Keychain",
  };
  /** What `secret_storage_status` returns. */
  secretStorage: Json = { state: "ready" };
  /** Why `secret_storage_status` fails; `null` lets it through. */
  secretStorageStatusError: string | null = null;
  /** The code `secret_storage_reset` fails with; `null` lets it through. */
  secretStorageResetError: string | null = null;
  /** What `relay_devices` returns. */
  relayDevices: Json[] = [];
  /** Why the next `relay_connect` fails; `null` lets it through. */
  relayConnectError: string | null = null;
  /** Set to keep `relay_connect` opening until the test calls the entries. */
  heldOpens: (() => void)[] | null = null;
  /** How often each relayed connection was left: an open that finishes afterwards is refused. */
  private readonly left = new Map<string, number>();
  /** What `resume_connections` does; nothing by default. */
  onResume: () => void = () => {};
  /** The desktop's factories; a decision announces `factory-updated` on the caller's connection. */
  readonly factories = new FactoryFixture((c, id) => this.factoryUpdated(c, id));

  constructor(options: MockHostOptions = {}) {
    const profile = options.profile ?? "desktop";
    const servesInbox = profile === "desktop" || profile === "server";
    this.handlers.set("capabilities", capabilitiesReply(profile, options.features, options.role));
    for (const [method, handler] of Object.entries(this.defaults())) {
      if (method === INBOX_METHOD && !servesInbox) continue;
      // Only the desktop serves the factory methods (#1187).
      if (method.startsWith("factory_") && profile !== "desktop") continue;
      this.handlers.set(method, handler);
    }
  }

  /** A `Foreground` source the test fires with `comeToForeground()`. */
  readonly foreground = {
    onForeground: (handler: () => void): Unlisten => {
      this.foregroundHandlers.add(handler);
      return () => this.foregroundHandlers.delete(handler);
    },
  };

  comeToForeground(): void {
    for (const h of [...this.foregroundHandlers]) h();
  }

  /** Replace the reply for `method`. Throw a string to fail like the host. */
  reply(method: MethodName | string, handler: RpcHandler): void {
    this.handlers.set(method, handler);
  }

  /** Hold calls to `method` until the test settles them, in any order. */
  hold(method: string): HeldCall[] {
    const list: HeldCall[] = [];
    this.held.set(method, list);
    return list;
  }

  release(method: string): void {
    this.held.delete(method);
  }

  /**
   * Hold the replies of a Tauri command (`connect_saved`, `connection_states`).
   * Each reply is computed when the command is invoked, as the native side
   * would, and delivered when the test calls its entry.
   */
  holdCommand(command: string): (() => void)[] {
    const list: (() => void)[] = [];
    this.heldCommands.set(command, list);
    return list;
  }

  /** `send_rpc` calls, optionally for one method. */
  rpcCalls(method?: string): { method: string; params: Json; connectionId: string }[] {
    return this.calls
      .filter((c) => c.command === "send_rpc")
      .map((c) => ({
        method: str(c.args, "method") ?? "",
        params: asRecord(c.args.params) ?? {},
        connectionId: str(c.args, "connectionId") ?? "",
      }))
      .filter((c) => method === undefined || c.method === method);
  }

  /** The machines `list_saved_connections` returns. */
  setSaved(connections: SavedConnectionWire[]): void {
    this.saved = connections;
  }

  setInbox(feed: InboxWire): void {
    this.inbox = feed;
  }

  /** Emit any Tauri event. */
  emit(event: string, payload: unknown): void {
    for (const h of [...(this.listeners.get(event) ?? [])]) h(payload);
  }

  /** B1's `connection-state` for `id`. */
  setState(id: string, state: LinkState, lastDataAt: number | null = null): void {
    const status = { ...state, connection_id: id, last_data_at: lastDataAt } as ConnectionStatus;
    this.states.set(id, status);
    this.emit(CONNECTION_STATE_EVENT, status);
  }

  /** Set the state without telling anyone (what `connection_states()` will report). */
  setStateQuietly(id: string, state: LinkState): void {
    this.states.set(id, { ...state, connection_id: id, last_data_at: null } as ConnectionStatus);
  }

  /** The link dropped. */
  drop(id: string, attempt = 1): void {
    this.setState(id, { state: "reconnecting", attempt, next_retry_at: Date.now() + 1000 });
  }

  /** A reconnect as B1 reports it: `connected`, then `connection-resumed`. */
  reconnect(id: string): void {
    this.setState(id, { state: "connected" });
    this.emit(CONNECTION_RESUMED_EVENT, { connection_id: id });
  }

  /** What B1's `resume_connections` does for `id`: a link that is down reconnects now; a live one stays as it is. */
  resumeIfDown(id: string): void {
    if (this.states.get(id)?.state !== "connected") this.reconnect(id);
  }

  /**
   * A relayed session is over (`src-mobile/src/relay_link.rs`). `reason` is a
   * code, or null for one the native side does not know; nothing retries.
   */
  endSession(id: string, reason: string | null = "connection_lost"): void {
    this.setState(id, { state: "ended", reason } as LinkState);
  }

  /** `relay_push_wake` reopened `machine`: its state, then `relay-woken`. */
  wake(machine: { id: string; name: string }): void {
    this.setState(machine.id, { state: "connected" });
    this.emit("relay-woken", machine);
  }

  /** The native side forgets relayed sessions without an event: the webview asked for it. */
  private closeRelayed(): void {
    for (const d of this.relayDevices) this.leave(`relay:${str(d, "device_id")}`);
    for (const id of [...this.states.keys()]) if (id.startsWith("relay:")) this.leave(id);
  }

  private leave(id: string): void {
    this.left.set(id, (this.left.get(id) ?? 0) + 1);
    this.states.delete(id);
  }

  /** The session is up: register it, as `open_relayed` in `src-mobile` does. */
  private finishOpen(deviceId: string, ticket: number | undefined): Promise<{ id: string; name: string }> {
    const id = `relay:${deviceId}`;
    if (this.relayConnectError !== null) return Promise.reject(this.relayConnectError);
    if (this.left.get(id) !== ticket) return Promise.reject("The machine was closed while it was opening.");
    const replaced = this.states.get(id)?.state === "connected";
    this.setState(id, { state: "connected" });
    if (replaced) this.emit(CONNECTION_RESUMED_EVENT, { connection_id: id });
    const device = this.relayDevices.find((d) => str(d, "device_id") === deviceId);
    return Promise.resolve({ id, name: (device && str(device, "name")) ?? "Relayed machine" });
  }

  /**
   * A relayed session's role changed to `role`: later `capabilities`
   * replies say it, and the host's `relay-role-changed` event is played.
   */
  roleChanged(id: string, role: string): void {
    const current = this.handlers.get("capabilities");
    this.handlers.set("capabilities", (params, connectionId) => {
      const reply = current?.(params, connectionId);
      return { ...(asRecord(reply) ?? {}), role };
    });
    this.emit(RELAY_ROLE_CHANGED_EVENT, { connection_id: id, payload: { role } });
  }

  /** The desktop's `factory-updated` for connection `id`: `{factory_id}` only. */
  factoryUpdated(id: string, factoryId: string): void {
    this.emit(FACTORY_UPDATED_EVENT, { connection_id: id, payload: { factory_id: factoryId } });
  }

  /** The Inbox change event for `id`, as A1's host sends it: `{workspace_id}` only. */
  inboxChanged(id: string, workspaceId = "ws-1"): void {
    this.emit(INBOX_CHANGED_EVENT, { connection_id: id, payload: { workspace_id: workspaceId } });
  }

  // ---------- Transport ----------

  invoke(command: string, args: Record<string, unknown> = {}): Promise<unknown> {
    this.calls.push({ command, args });
    const reply = this.invokeNow(command, args);
    const held = this.heldCommands.get(command);
    if (!held) return reply;
    return new Promise((resolve, reject) => held.push(() => reply.then(resolve, reject)));
  }

  private invokeNow(command: string, args: Record<string, unknown>): Promise<unknown> {
    switch (command) {
      case "send_rpc":
        return this.rpc(
          str(args, "connectionId") ?? "",
          str(args, "method") ?? "",
          asRecord(args.params) ?? {},
        );
      case "connection_states":
        return Promise.resolve([...this.states.values()]);
      case "resume_connections":
        this.onResume();
        return Promise.resolve(null);
      case "list_saved_connections":
        return Promise.resolve(this.saved.map((c) => ({ ...c })));
      case "pair_with_connection_string": {
        const text = str(args, "connectionString") ?? "";
        if (!/^claudette:\/\//.test(text)) return Promise.reject("That is not a Claudette pairing code.");
        const connection = { ...MOCK_SAVED[0], id: `paired-${this.saved.length + 1}`, name: "Paired desktop" };
        this.saved.push(connection);
        return Promise.resolve({ connection });
      }
      case "forget_connection": {
        const id = str(args, "id") ?? "";
        this.saved = this.saved.filter((c) => c.id !== id);
        return Promise.resolve(null);
      }
      case "secret_storage_status":
        if (this.secretStorageStatusError) return Promise.reject(this.secretStorageStatusError);
        return Promise.resolve(this.secretStorage);
      case "secret_storage_reset":
        if (this.secretStorageResetError) return Promise.reject({ code: this.secretStorageResetError });
        this.secretStorage = { state: "ready" };
        this.saved = [];
        return Promise.resolve(null);
      case "classify_scan":
        return Promise.resolve(classifyScan(str(args, "content") ?? ""));
      case "relay_status":
        return Promise.resolve(this.relay);
      case "relay_devices":
        return Promise.resolve(this.relayDevices);
      case "relay_connect": {
        const id = str(args, "deviceId") ?? "";
        const ticket = this.left.get(`relay:${id}`);
        const held = this.heldOpens;
        if (!held) return this.finishOpen(id, ticket);
        return new Promise<void>((resolve) => held.push(resolve)).then(() => this.finishOpen(id, ticket));
      }
      case "relay_cancel":
      case "relay_turn_on":
        return Promise.resolve(null);
      case "relay_turn_off":
      case "relay_reset":
        this.closeRelayed();
        return Promise.resolve(null);
      case "disconnect":
        this.leave(str(args, "id") ?? "");
        return Promise.resolve(null);
      case "connect_saved": {
        const id = str(args, "id") ?? "";
        if (!this.states.has(id)) this.states.set(id, { connection_id: id, state: "connected", last_data_at: null });
        return Promise.resolve({
          id,
          name: this.saved.find((c) => c.id === id)?.name ?? "Mock desktop",
          host: "127.0.0.1",
          port: 7683,
          created_at: "2026-12-09T00:00:00Z",
          status: this.states.get(id),
        });
      }
      default:
        return Promise.reject(`Unknown command: ${command}`);
    }
  }

  listen(event: string, handler: (payload: unknown) => void): Promise<Unlisten> {
    let set = this.listeners.get(event);
    if (!set) {
      set = new Set();
      this.listeners.set(event, set);
    }
    set.add(handler);
    return Promise.resolve(() => {
      set.delete(handler);
    });
  }

  private rpc(connectionId: string, method: string, params: Json): Promise<unknown> {
    const state = this.states.get(connectionId);
    if (!state) return Promise.reject(`No active connection with id ${connectionId}`);
    if (state.state !== "connected") {
      return Promise.reject({
        kind: "offline",
        connection_id: connectionId,
        message: "Not connected to the server; the request was not sent.",
      });
    }
    const held = this.held.get(method);
    if (held) {
      return new Promise((resolve, reject) => held.push({ method, params, resolve, reject }));
    }
    const handler = this.handlers.get(method);
    if (!handler) return Promise.reject(`Unknown method: ${method}`);
    try {
      return Promise.resolve(handler(params, connectionId));
    } catch (e) {
      return Promise.reject(e);
    }
  }

  /** Remove an answered item from the feed and announce it, as A1's host does. */
  private answer(params: Json, kind: string, connectionId: string): null {
    const toolUseId = str(params, "tool_use_id");
    const chatId = str(params, "chat_session_id");
    const index = this.inbox.needs_you.findIndex(
      (i) => i.kind === kind && i.tool_use_id === toolUseId && i.chat_session_id === chatId,
    );
    // The hosts' wording for an item another client answered first.
    if (index < 0) throw `No pending permission request for tool_use_id ${toolUseId} (pending: [])`;
    this.inbox = { ...this.inbox, needs_you: this.inbox.needs_you.filter((_, i) => i !== index) };
    queueMicrotask(() => this.inboxChanged(connectionId));
    return null;
  }

  private defaults(): Record<string, RpcHandler> {
    const workspace = {
      id: "ws-1",
      name: "fix-login",
      repository_id: "repo-1",
      branch_name: "fix/login",
      worktree_path: "/tmp/ws-1",
      status: "Active",
    };
    const session = {
      id: "chat-1",
      workspace_id: "ws-1",
      name: "Fix login",
      archived: false,
      created_at: "2026-12-09T09:00:00Z",
    };
    return {
      load_initial_data: () => ({
        repositories: [{ id: "repo-1", name: "claudette", path: "/tmp/claudette" }],
        workspaces: [workspace],
        worktree_base_dir: "/tmp",
      }),
      list_chat_sessions: () => [session],
      get_chat_session: () => session,
      create_chat_session: (p) => ({ ...session, id: "chat-new", workspace_id: str(p, "workspace_id") }),
      load_chat_history: () => [],
      get_chat_snapshot: () => ({
        session,
        messages: [],
        attachments: [],
        completed_turns: [],
        pending_controls: [],
        has_more: false,
        total_count: 0,
      }),
      send_chat_message: () => null,
      stop_agent: () => null,
      submit_agent_answer: (p, c) => this.answer(p, "question", c),
      submit_plan_approval: (p, c) => this.answer(p, "plan", c),
      submit_agent_approval: (p, c) => this.answer(p, "permission", c),
      load_diff_files: () => ({ files: [], merge_base: "abc123", staged_files: null }),
      load_file_diff: (p) => ({ path: str(p, "file_path"), hunks: [], is_binary: false }),
      load_commit_file_diff: (p) => ({ path: str(p, "file_path"), hunks: [], is_binary: false }),
      restore_workspace: () => null,
      [INBOX_METHOD]: () => ({
        needs_you: this.inbox.needs_you,
        running: this.inbox.running,
        summary: this.inbox.summary ?? {
          running: this.inbox.running.length,
          needs_you: this.inbox.needs_you.length,
          server_time: Date.parse("2026-12-09T10:05:00Z"),
        },
      }),
      list_workspace_commits: () => ({ merge_base: "abc123", commits: [], truncated: false }),
      get_pr_status: (p) => ({
        workspace_id: str(p, "workspace_id"),
        provider: null,
        pull_request: null,
        checks: [],
        ci_status: null,
        error: null,
      }),
      create_pull_request: (p) => ({
        created: true,
        pull_request: {
          number: 1,
          title: str(p, "title"),
          state: p.draft === true ? "draft" : "open",
          url: "https://example.invalid/pr/1",
          author: "",
          branch: "claudette/fix-login",
          base: str(p, "base"),
          draft: p.draft === true,
          ci_status: null,
        },
      }),
      get_workspace_churn: (p) =>
        (Array.isArray(p.workspace_ids) ? p.workspace_ids : []).map((id) => ({
          workspace_id: id,
          additions: 0,
          deletions: 0,
          commits: 0,
        })),
      get_usage_summary: () => ({ today: emptyRange(), "30d": emptyRange() }),
      get_plan_limits: () => ({
        providers: ["claude", "codex", "antigravity"].map((provider) => ({
          provider,
          available: false,
          reason: "not_loaded",
          plan: null,
          windows: [],
          fetched_at_ms: null,
        })),
      }),
      list_models: () => ({
        backends: [
          {
            id: "anthropic",
            label: "Claude Code",
            kind: "anthropic",
            default_model: "opus",
            models: [],
            supports_thinking: true,
            supports_effort: true,
            supports_fast_mode: true,
            reasoning: "claude",
          },
        ],
        default_backend_id: "anthropic",
      }),
      send_chat_photos: () => ({ ok: true }),
      factory_portfolio: () => this.factories.portfolio(),
      factory_get_overview: (p) => this.factories.overview(p),
      factory_task_review_rounds: (p) => this.factories.reviewRounds(p),
      factory_owner_action_complete: (p, c) => this.factories.complete(p, c),
      factory_review_loop_answer: (p, c) => this.factories.answer(p, c),
    };
  }
}
