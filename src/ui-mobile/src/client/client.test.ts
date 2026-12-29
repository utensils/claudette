import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FEATURE } from "./capabilities";
import { MobileClient } from "./client";
import { CONNECTION_STATE_EVENT } from "./connection";
import { RpcFailure } from "./errors";
import { MockHost, wireQuestion, type HostProfile } from "./mockHost";
import { CHANGES_FEATURE, INBOX_CHANGED_EVENT, INBOX_FEATURE, INBOX_METHOD } from "./provisional";
import { modelChoices } from "./claudeModels";

const C = "conn-1";

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-12-09T12:00:00Z"));
});

afterEach(() => {
  vi.useRealTimers();
});

/** Let promises and due timers run. */
const settle = (ms = 0) => vi.advanceTimersByTimeAsync(ms);

async function connected(profile: HostProfile = "desktop") {
  const host = new MockHost({ profile });
  host.setInbox({ needs_you: [wireQuestion()], running: [] });
  const client = new MobileClient({ transport: host, foreground: host.foreground });
  await client.start();
  await client.connect(C);
  await settle();
  return { host, client, session: client.session(C) };
}

describe("capability gating", () => {
  it("a desktop host: shows what it advertises", async () => {
    const { session, host } = await connected("desktop");
    expect(session.capabilities.get().status).toBe("known");
    expect(session.supports(FEATURE.chat)).toBe(true);
    expect(session.supports(INBOX_FEATURE)).toBe(true);
    expect(session.supports(CHANGES_FEATURE.createPr)).toBe(true);
    expect(host.rpcCalls(INBOX_METHOD)).toHaveLength(1);
    expect(session.inbox.state.needsYou).toHaveLength(1);
  });

  it("a headless server: hides what only the desktop serves", async () => {
    const { session } = await connected("server");
    expect(session.supports(FEATURE.diff)).toBe(true);
    expect(session.supports(INBOX_FEATURE)).toBe(true);
    expect(session.supports(CHANGES_FEATURE.createPr)).toBe(false);
    expect(session.supports(CHANGES_FEATURE.prStatus)).toBe(false);
    expect(session.supports(CHANGES_FEATURE.commits)).toBe(true);
    expect(session.supports(CHANGES_FEATURE.churn)).toBe(true);
  });

  it.each(["legacy-desktop", "legacy-server"] as const)(
    "a %s host: the baseline only, and the Inbox RPC is never sent",
    async (profile) => {
      const { session, host } = await connected(profile);
      const caps = session.capabilities.get();
      expect(caps.status).toBe("known");
      expect(caps.status === "known" && caps.capabilities.legacy).toBe(true);
      expect(session.supports(FEATURE.planApproval)).toBe(true);
      expect(session.supports(INBOX_FEATURE)).toBe(false);
      expect(host.rpcCalls(INBOX_METHOD)).toHaveLength(0);
      host.inboxChanged(C);
      await settle(1000);
      expect(host.rpcCalls(INBOX_METHOD)).toHaveLength(0);
    },
  );

  it("unknown until the host answers, then retried on the next link-up", async () => {
    const host = new MockHost();
    const client = new MobileClient({ transport: host, foreground: host.foreground });
    await client.start();
    const session = client.session(C);
    expect(session.supports(FEATURE.chat)).toBe(false);

    host.reply("capabilities", () => {
      throw "Must authenticate first";
    });
    await client.connect(C);
    await settle();
    expect(session.capabilities.get().status).toBe("failed");
    expect(session.supports(FEATURE.chat)).toBe(false);

    host.reply("capabilities", () => ({ features: ["chat"] }));
    host.drop(C);
    host.reconnect(C);
    await settle();
    expect(session.supports(FEATURE.chat)).toBe(true);
  });

  it("combines features with the role the host's refusal reveals", async () => {
    const { session, host } = await connected("desktop");
    expect(session.can(FEATURE.planApproval, "submit_plan_approval")).toBe(true);
    host.reply("submit_plan_approval", () => {
      throw "Forbidden: submit_plan_approval needs the Approver role; this device is a Viewer";
    });
    await expect(
      session.rpc.call("submit_plan_approval", { chat_session_id: "c", tool_use_id: "t", approved: true }),
    ).rejects.toBeInstanceOf(RpcFailure);
    expect(session.role.get()).toBe("viewer");
    expect(session.can(FEATURE.planApproval, "submit_plan_approval")).toBe(false);
    expect(session.can(FEATURE.chat, "load_chat_history")).toBe(true);
  });
});

describe("reconnect and resume", () => {
  it("refetches capabilities and the Inbox exactly once per reconnect", async () => {
    const { host } = await connected();
    expect(host.rpcCalls("capabilities")).toHaveLength(1);
    expect(host.rpcCalls(INBOX_METHOD)).toHaveLength(1);

    host.drop(C);
    host.drop(C, 2);
    host.reconnect(C); // `connected`, then `connection-resumed`, as B1 emits them
    await settle();
    expect(host.rpcCalls("capabilities")).toHaveLength(2);
    expect(host.rpcCalls(INBOX_METHOD)).toHaveLength(2);
  });

  it("syncs once when `connection-resumed` arrives before `connected`", async () => {
    const { host } = await connected();
    host.drop(C);
    host.setStateQuietly(C, { state: "connected" }); // the link is up; its event comes last
    host.emit("connection-resumed", { connection_id: C });
    host.setState(C, { state: "connected" });
    await settle();
    expect(host.rpcCalls("capabilities")).toHaveLength(2);
    expect(host.rpcCalls(INBOX_METHOD)).toHaveLength(2);
  });

  it("foreground calls resume_connections and joins a reconnect's sync", async () => {
    const { host } = await connected();
    host.drop(C);
    host.onResume = () => host.resumeIfDown(C);
    host.comeToForeground();
    host.comeToForeground();
    await settle();
    expect(host.calls.filter((c) => c.command === "resume_connections")).toHaveLength(2);
    expect(host.rpcCalls("capabilities")).toHaveLength(2);
    expect(host.rpcCalls(INBOX_METHOD)).toHaveLength(2);
  });

  it("syncs on `connection-resumed` when the webview missed the drop", async () => {
    const { host, client } = await connected();
    // Suspended: `reconnecting` and `connected` never reached the webview.
    host.emit("connection-resumed", { connection_id: C });
    await settle();
    expect(client.connections.get(C)?.state).toBe("connected");
    expect(host.rpcCalls("capabilities")).toHaveLength(2);
    expect(host.rpcCalls(INBOX_METHOD)).toHaveLength(2);
  });

  it("bumps the screens' link-up signal once per reconnect", async () => {
    const { host, session } = await connected();
    expect(session.linkUps.get()).toBe(1);
    host.drop(C);
    host.reconnect(C);
    await settle();
    expect(session.linkUps.get()).toBe(2);
  });

  it("does not re-send a message that failed offline", async () => {
    const { host, session } = await connected();
    host.drop(C);
    await session.rpc
      .call("send_chat_message", { chat_session_id: "c", content: "hi", message_id: "m1" })
      .catch(() => {});
    host.reconnect(C);
    await settle(10_000);
    expect(host.rpcCalls("send_chat_message")).toHaveLength(1);
  });

  it("retries failed capabilities on the next connect while the link stays up", async () => {
    const { host, client, session } = await connected();
    host.reply("capabilities", () => {
      throw "Must authenticate first";
    });
    host.drop(C);
    host.reconnect(C);
    await settle();
    expect(session.capabilities.get().status).toBe("failed");
    host.reply("capabilities", () => ({ features: ["chat"] }));
    await client.connect(C);
    await settle();
    expect(session.supports(FEATURE.chat)).toBe(true);
  });

  it("drops a capabilities reply from an earlier up-period that arrives last", async () => {
    const { host, session } = await connected();
    const held = host.hold("capabilities");
    host.drop(C);
    host.reconnect(C);
    host.drop(C);
    host.reconnect(C);
    await settle();
    expect(held).toHaveLength(2);
    held[1].resolve({ features: ["chat", "diff"] });
    await settle();
    held[0].resolve({ features: ["chat"] });
    await settle();
    expect(session.supports(FEATURE.diff)).toBe(true);
  });

  it("foreground while connected refetches the Inbox only", async () => {
    const { host } = await connected();
    host.comeToForeground();
    await settle();
    expect(host.rpcCalls("capabilities")).toHaveLength(1);
    expect(host.rpcCalls(INBOX_METHOD)).toHaveLength(2);
  });

  it("offline: keeps the last feed and when it arrived", async () => {
    const { host, session } = await connected();
    const firstUpdate = session.inbox.state.updatedAt;
    expect(firstUpdate).toBe(Date.parse("2026-12-09T12:00:00Z"));
    await settle(60_000);
    host.setState(C, { state: "offline", since: Date.now(), attempt: 5, next_retry_at: Date.now() + 30_000 });
    host.comeToForeground(); // not connected: no fetch is attempted
    await session.inbox.refresh(); // a screen's pull-to-refresh
    expect(session.inbox.state.needsYou).toHaveLength(1);
    expect(session.inbox.state.updatedAt).toBe(firstUpdate);
    expect(session.inbox.state.error?.kind).toBe("offline");
  });

  it("does not let the cold-start snapshot overwrite a newer event", async () => {
    const host = new MockHost();
    host.setStateQuietly(C, { state: "reconnecting", attempt: 1, next_retry_at: 0 });
    const replies = host.holdCommand("connection_states");
    const client = new MobileClient({ transport: host, foreground: host.foreground });
    const started = client.start();
    await settle();
    host.reconnect(C); // newer than the snapshot being read
    replies[0]();
    await started;
    await settle();
    expect(client.connections.get(C)?.state).toBe("connected");
  });

  it("does not let connect_saved's reply overwrite a newer event", async () => {
    const host = new MockHost();
    host.setInbox({ needs_you: [wireQuestion()], running: [] });
    host.setStateQuietly(C, { state: "reconnecting", attempt: 3, next_retry_at: 0 });
    const client = new MobileClient({ transport: host, foreground: host.foreground });
    await client.start();
    const replies = host.holdCommand("connect_saved");
    const connecting = client.connect(C); // the host answers `reconnecting`...
    await settle();
    host.reconnect(C); // ...then the retry lands, and its events arrive first
    await settle();
    replies[0]();
    const result = await connecting;
    await settle();
    expect(result.status?.state).toBe("reconnecting"); // the reply as sent
    expect(client.connections.get(C)?.state).toBe("connected");
    expect(host.rpcCalls("capabilities")).toHaveLength(1);
    expect(host.rpcCalls(INBOX_METHOD)).toHaveLength(1);
    expect(client.session(C).inbox.state.needsYou).toHaveLength(1);
  });
});

describe("the Inbox change event", () => {
  it("refetches once per burst", async () => {
    const { host } = await connected();
    host.inboxChanged(C);
    host.inboxChanged(C);
    await settle(50);
    host.inboxChanged(C);
    await settle(1000);
    expect(host.rpcCalls(INBOX_METHOD)).toHaveLength(2);
  });

  it("an answered item disappears and the change event confirms it", async () => {
    const { host, session } = await connected();
    const item = session.inbox.state.needsYou[0];
    const outcome = await session.inbox.answer(item.id, { kind: "question", answers: { Database: "SQLite" } });
    expect(outcome).toEqual({ status: "answered" });
    expect(host.rpcCalls("submit_agent_answer")[0].params).toMatchObject({
      chat_session_id: item.chatSessionId,
      tool_use_id: item.toolUseId,
      answers: { Database: "SQLite" },
    });
    host.inboxChanged(C);
    await settle(1000);
    expect(session.inbox.state.needsYou).toHaveLength(0);
  });
});

describe("tolerance", () => {
  it("ignores unknown events and unreadable payloads", async () => {
    const { host, client, session } = await connected();
    host.emit("some-future-event", { connection_id: C, payload: { x: 1 } });
    host.emit(CONNECTION_STATE_EVENT, { connection_id: C, state: "teleporting" });
    host.emit(CONNECTION_STATE_EVENT, "garbage");
    host.emit(CONNECTION_STATE_EVENT, null);
    host.emit("connection-resumed", 7);
    host.emit(INBOX_CHANGED_EVENT, { nope: true });
    host.emit(INBOX_CHANGED_EVENT, { connection_id: "someone-else" });
    await settle(1000);
    expect(client.connections.get(C)?.state).toBe("connected");
    expect(host.rpcCalls("capabilities")).toHaveLength(1);
    expect(session.inbox.state.needsYou).toHaveLength(1);
  });

  it("reads a state with unknown fields and missing optional ones", async () => {
    const { host, client } = await connected();
    host.emit(CONNECTION_STATE_EVENT, { connection_id: C, state: "offline", since: 5, extra: [1] });
    expect(client.connections.get(C)).toEqual({
      connection_id: C,
      state: "offline",
      since: 5,
      attempt: 0,
      next_retry_at: 0,
      last_data_at: null,
    });
    host.emit(CONNECTION_STATE_EVENT, { connection_id: C, state: "auth_failed", reason: "new_reason" });
    expect(client.connections.get(C)).toMatchObject({ state: "auth_failed", reason: null });
  });

  it("surfaces an offline send as B1's typed error", async () => {
    const { host, session } = await connected();
    host.drop(C);
    const err = await session.rpc
      .call("send_chat_message", { chat_session_id: "c", content: "hi", message_id: "m1" })
      .catch((e: unknown) => e);
    expect(err).toBeInstanceOf(RpcFailure);
    expect(err instanceof RpcFailure && err.error).toEqual({
      kind: "offline",
      connectionId: C,
      message: "Not connected to the server; the request was not sent.",
    });
  });
});

describe("relayed connections", () => {
  async function started() {
    const host = new MockHost();
    const client = new MobileClient({ transport: host, foreground: host.foreground });
    await client.start();
    return { host, client };
  }

  it("connectRelayed() syncs the session it opens, once", async () => {
    const { host, client } = await started();
    expect(await client.connectRelayed("d1")).toEqual({ id: "relay:d1", name: "Relayed machine" });
    await settle();
    expect(client.connections.isConnected("relay:d1")).toBe(true);
    expect(host.rpcCalls("capabilities")).toHaveLength(1);
    expect(client.session("relay:d1").supports(FEATURE.chat)).toBe(true);
  });

  it("a session that ended before connectRelayed() returned is not connected", async () => {
    const { host, client } = await started();
    const replies = host.holdCommand("relay_connect");
    const opening = client.connectRelayed("d1");
    host.endSession("relay:d1", "access_revoked");
    replies[0]();
    await opening;
    await settle();
    expect(client.connections.get("relay:d1")).toMatchObject({ state: "ended", reason: "access_revoked" });
  });

  it("removeRelayed() drops relayed connections only", async () => {
    const { host, client } = await started();
    await client.connect(C);
    await client.connectRelayed("d1");
    host.endSession("relay:d1");
    client.removeRelayed();
    expect(client.connections.get("relay:d1")).toBeUndefined();
    expect(client.connections.isConnected(C)).toBe(true);
  });
});

describe("lifecycle", () => {
  it("stops refetching a removed connection", async () => {
    const { host, client } = await connected();
    client.remove(C);
    expect(client.connections.get(C)).toBeUndefined();
    host.inboxChanged(C);
    host.comeToForeground();
    await settle(1000);
    expect(host.rpcCalls(INBOX_METHOD)).toHaveLength(1);
  });

  it("keeps two live connections apart", async () => {
    const { host, client } = await connected();
    await client.connect("conn-2");
    await settle();
    expect(host.rpcCalls("capabilities").map((c) => c.connectionId)).toEqual([C, "conn-2"]);
    host.drop("conn-2");
    host.reconnect("conn-2");
    host.inboxChanged(C);
    await settle(1000);
    const inboxCalls = host.rpcCalls(INBOX_METHOD).map((c) => c.connectionId);
    expect(inboxCalls.filter((id) => id === C)).toHaveLength(2); // connect + change event
    expect(inboxCalls.filter((id) => id === "conn-2")).toHaveLength(2); // connect + reconnect
    expect(host.rpcCalls("capabilities")).toHaveLength(3);
    expect(client.connections.get(C)?.state).toBe("connected");
  });

  it("removes listeners when stopped before they finished installing", async () => {
    const host = new MockHost();
    const client = new MobileClient({ transport: host, foreground: host.foreground });
    const started = client.start();
    client.stop();
    await started;
    host.setState(C, { state: "connected" });
    await settle();
    expect(client.connections.get(C)).toBeUndefined();
  });

  it("can start again after a listener failed to install", async () => {
    const host = new MockHost();
    const listen = host.listen.bind(host);
    let fail = true;
    host.listen = (event, handler) => (fail ? Promise.reject("no event system") : listen(event, handler));
    const client = new MobileClient({ transport: host, foreground: host.foreground });
    await expect(client.start()).rejects.toBe("no event system");
    fail = false;
    await client.start();
    host.setState(C, { state: "connected" });
    await settle();
    expect(client.connections.get(C)?.state).toBe("connected");
  });
});

describe("role and the checking state", () => {
  it("prefers the role the capabilities reply carries", async () => {
    const host = new MockHost();
    host.reply("capabilities", () => ({ features: [FEATURE.planApproval], role: "viewer" }));
    const client = new MobileClient({ transport: host, foreground: host.foreground });
    await client.start();
    const session = client.session(C);
    expect(session.gate(FEATURE.planApproval)).toBe("checking");
    await client.connect(C);
    await settle();
    expect(session.effectiveRole()).toBe("viewer");
    expect(session.gate(FEATURE.planApproval, "submit_plan_approval")).toBe("unsupported");
    expect(session.gate(FEATURE.planApproval, "get_chat_snapshot")).toBe("supported");
  });
});

describe("the role in the capabilities reply", () => {
  async function withRole(role?: string) {
    const host = new MockHost({ profile: "desktop", role });
    const client = new MobileClient({ transport: host, foreground: host.foreground });
    await client.start();
    await client.connect(C);
    await settle();
    return { host, client, session: client.session(C) };
  }

  it("gates role-limited controls from the reply before any refusal", async () => {
    const { session, host } = await withRole("collaborator");
    expect(session.effectiveRole()).toBe("collaborator");
    expect(session.can(FEATURE.chat, "send_chat_message")).toBe(true);
    expect(session.can(FEATURE.planApproval, "submit_plan_approval")).toBe(false);
    expect(host.rpcCalls("submit_plan_approval")).toHaveLength(0);
  });

  it("a host without the field: nothing hidden until a refusal teaches the role", async () => {
    const { session } = await withRole(undefined);
    expect(session.effectiveRole()).toBeNull();
    expect(session.can(FEATURE.planApproval, "submit_plan_approval")).toBe(true);
  });

  it("a role from a newer host that this client doesn't know gates as a Viewer", async () => {
    const { session } = await withRole("admiral");
    expect(session.effectiveRole()).toBe("viewer");
    expect(session.can(FEATURE.chat, "send_chat_message")).toBe(false);
    expect(session.can(FEATURE.chat, "load_chat_history")).toBe(true);
  });

  it("asks again when a relayed session's role changes, without a link-up or an Inbox fetch", async () => {
    const { session, host } = await withRole("operator");
    const linkUps = session.linkUps.get();
    const inboxFetches = host.rpcCalls(INBOX_METHOD).length;
    host.roleChanged(C, "viewer");
    await settle();
    expect(host.rpcCalls("capabilities")).toHaveLength(2);
    expect(session.effectiveRole()).toBe("viewer");
    expect(session.can(FEATURE.restoreWorkspace, "restore_workspace")).toBe(false);
    expect(session.linkUps.get()).toBe(linkUps);
    expect(host.rpcCalls(INBOX_METHOD)).toHaveLength(inboxFetches);
  });

  it("asks again, once, when refusals name a role other than the reply's", async () => {
    const { session, host } = await withRole("operator");
    const held = host.hold("capabilities");
    host.reply("restore_workspace", () => {
      throw "Forbidden: restore_workspace needs the Operator role; this device is a Viewer";
    });
    for (let i = 0; i < 2; i++) {
      await expect(session.rpc.call("restore_workspace", { workspace_id: "w" })).rejects.toBeInstanceOf(
        RpcFailure,
      );
    }
    expect(held).toHaveLength(1);
    // The reply's role stands until the host answers again.
    expect(session.effectiveRole()).toBe("operator");
    held[0].resolve({ features: [FEATURE.restoreWorkspace], role: "viewer" });
    await settle();
    expect(session.effectiveRole()).toBe("viewer");
    expect(session.capabilities.get().status).toBe("known");
  });

  it("a second role change during a refetch asks once more and ends on the last role", async () => {
    const { session, host } = await withRole("viewer");
    const held = host.hold("capabilities");
    host.roleChanged(C, "approver");
    await settle();
    host.roleChanged(C, "operator");
    await settle();
    expect(held).toHaveLength(1);
    held[0].resolve({ features: [FEATURE.chat], role: "approver" });
    await settle();
    expect(held).toHaveLength(2);
    held[1].resolve({ features: [FEATURE.chat], role: "operator" });
    await settle();
    expect(held).toHaveLength(2);
    expect(session.effectiveRole()).toBe("operator");
  });

  it("a role change retries capabilities that failed", async () => {
    const host = new MockHost({ profile: "desktop" });
    host.reply("capabilities", () => {
      throw "the host is busy";
    });
    const client = new MobileClient({ transport: host, foreground: host.foreground });
    await client.start();
    await client.connect(C);
    await settle();
    const session = client.session(C);
    expect(session.capabilities.get().status).toBe("failed");
    host.reply("capabilities", () => ({ features: [FEATURE.chat] }));
    host.roleChanged(C, "viewer");
    await settle();
    expect(session.capabilities.get().status).toBe("known");
    expect(session.effectiveRole()).toBe("viewer");
  });

  it("drops a refreshed reply that a reconnect overtook", async () => {
    const { session, host } = await withRole("operator");
    const held = host.hold("capabilities");
    host.roleChanged(C, "viewer");
    await settle();
    expect(held).toHaveLength(1);
    host.drop(C);
    host.reconnect(C);
    await settle();
    expect(held).toHaveLength(2);
    held[1].resolve({ features: [FEATURE.chat], role: "approver" });
    await settle();
    held[0].resolve({ features: [FEATURE.chat], role: "viewer" });
    await settle();
    expect(session.effectiveRole()).toBe("approver");
  });
});

describe("the model list", () => {
  it("lists the Claude Code models first, then each other backend's, labelled model then backend", () => {
    const backend = {
      kind: "ollama",
      default_model: "llama3",
      supports_thinking: false,
      supports_effort: false,
      supports_fast_mode: false,
      reasoning: "claude",
    };
    const options = modelChoices({
      default_backend_id: "anthropic",
      backends: [
        { ...backend, id: "anthropic", label: "Claude Code", kind: "anthropic", models: [] },
        {
          ...backend,
          id: "ollama",
          label: "Ollama",
          models: [
            { id: "llama3", label: "Llama 3", context_window_tokens: 8192 },
            { id: "qwen", label: "Qwen", context_window_tokens: 32768 },
          ],
        },
      ],
    });
    expect(options).toEqual([
      { id: "anthropic/opus", backend_id: "anthropic", model: "opus", label: "Opus 5.6 · Claude Code" },
      { id: "anthropic/sonnet", backend_id: "anthropic", model: "sonnet", label: "Sonnet 5.6 · Claude Code" },
      { id: "anthropic/haiku", backend_id: "anthropic", model: "haiku", label: "Haiku 5.5 · Claude Code" },
      { id: "anthropic/claude-fable-5-2", backend_id: "anthropic", model: "claude-fable-5-2", label: "Fable 5.2 · Claude Code" },
      { id: "ollama/llama3", backend_id: "ollama", model: "llama3", label: "Llama 3 · Ollama" },
      { id: "ollama/qwen", backend_id: "ollama", model: "qwen", label: "Qwen · Ollama" },
    ]);
  });
});
