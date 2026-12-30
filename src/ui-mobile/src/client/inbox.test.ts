import { describe, expect, it } from "vitest";
import { RpcFailure, type RpcError } from "./errors";
import { InboxStore, rpcInboxSource, type InboxAnswer, type InboxSource } from "./inbox";
import type { RpcClient } from "./methods";
import { wirePermission, wirePlan, wireQuestion, wireRunning } from "./mockHost";
import { decodeInboxFeed, type InboxFeed, type NeedsYouItem } from "./provisional";

interface Deferred<T> {
  resolve(v: T): void;
  reject(e: unknown): void;
}

/** A source whose fetches and answers the test settles by hand. */
function fakeSource() {
  const fetches: Deferred<InboxFeed>[] = [];
  const answers: { item: NeedsYouItem; answer: InboxAnswer; d: Deferred<void> }[] = [];
  const source: InboxSource = {
    fetch: () => new Promise<InboxFeed>((resolve, reject) => fetches.push({ resolve, reject })),
    answer: (item, answer) => new Promise<void>((resolve, reject) => answers.push({ item, answer, d: { resolve, reject } })),
  };
  return { source, fetches, answers };
}

const flush = () => new Promise<void>((r) => setTimeout(r, 0));

function feed(...needsYou: Record<string, unknown>[]): InboxFeed {
  const decoded = decodeInboxFeed({ needs_you: needsYou, running: [] });
  if (!decoded) throw new Error("bad feed");
  return decoded;
}

const offline: RpcError = { kind: "offline", connectionId: "c1", message: "Not connected" };

describe("InboxStore", () => {
  it("replaces the feed on each fetch, so a refetch never duplicates an item", async () => {
    const { source, fetches } = fakeSource();
    const inbox = new InboxStore(source, () => 1000);
    const q = wireQuestion();
    void inbox.refresh();
    fetches[0].resolve(feed(q));
    await flush();
    void inbox.refresh();
    fetches[1].resolve(feed(q, q));
    await flush();
    expect(inbox.state.needsYou.map((i) => i.id)).toEqual([`chat-1:${q.tool_use_id}`]); // the host's id
  });

  it("coalesces refreshes while one is in flight into one more fetch", async () => {
    const { source, fetches } = fakeSource();
    const inbox = new InboxStore(source);
    void inbox.refresh();
    void inbox.refresh();
    void inbox.refresh();
    expect(fetches).toHaveLength(1);
    fetches[0].resolve(feed());
    await flush();
    expect(fetches).toHaveLength(2);
    fetches[1].resolve(feed());
    await flush();
    expect(fetches).toHaveLength(2);
    // refreshOrJoin joins a fetch under way instead of queueing another.
    void inbox.refresh();
    void inbox.refreshOrJoin();
    fetches[2].resolve(feed());
    await flush();
    expect(fetches).toHaveLength(3);
  });

  it("keeps the last good feed and its time when a fetch fails offline", async () => {
    const { source, fetches } = fakeSource();
    let now = 1000;
    const inbox = new InboxStore(source, () => now);
    void inbox.refresh();
    fetches[0].resolve(feed(wireQuestion()));
    await flush();
    now = 5000;
    void inbox.refresh();
    fetches[1].reject(new RpcFailure(offline));
    await flush();
    expect(inbox.state.needsYou).toHaveLength(1);
    expect(inbox.state.updatedAt).toBe(1000);
    expect(inbox.state.error).toEqual(offline);
    expect(inbox.state.loading).toBe(false);
  });

  it("hides an item while it is answered and restores it if the answer fails", async () => {
    const { source, fetches, answers } = fakeSource();
    const inbox = new InboxStore(source);
    void inbox.refresh();
    fetches[0].resolve(feed(wireQuestion(), wirePermission()));
    await flush();
    const id = inbox.state.needsYou[0].id;

    const outcome = inbox.answer(id, { kind: "question", answers: { Database: "SQLite" } });
    expect(inbox.state.needsYou.map((i) => i.id)).not.toContain(id);
    expect(inbox.state.answering.has(id)).toBe(true);

    answers[0].d.reject(new RpcFailure(offline));
    expect(await outcome).toEqual({ status: "failed", error: offline });
    expect(inbox.state.needsYou[0].id).toBe(id);
    expect(inbox.state.answering.size).toBe(0);
  });

  it("sends once when the user taps twice", async () => {
    const { source, fetches, answers } = fakeSource();
    const inbox = new InboxStore(source);
    void inbox.refresh();
    fetches[0].resolve(feed(wirePermission()));
    await flush();
    const id = inbox.state.needsYou[0].id;
    const first = inbox.answer(id, { kind: "permission", approved: true });
    const second = inbox.answer(id, { kind: "permission", approved: true });
    expect(second).toBe(first);
    expect(answers).toHaveLength(1);
    answers[0].d.resolve();
    expect(await first).toEqual({ status: "answered" });
    // Once answered it is gone; a third tap sends nothing.
    expect(await inbox.answer(id, { kind: "permission", approved: true })).toEqual({ status: "gone" });
    expect(answers).toHaveLength(1);
  });

  it("removes an item the host says is no longer pending", async () => {
    const { source, fetches, answers } = fakeSource();
    const inbox = new InboxStore(source);
    void inbox.refresh();
    fetches[0].resolve(feed(wirePermission()));
    await flush();
    const id = inbox.state.needsYou[0].id;
    const outcome = inbox.answer(id, { kind: "permission", approved: false });
    answers[0].d.reject("No pending permission request for tool_use_id t (pending: [])");
    expect(await outcome).toEqual({ status: "gone" });
    expect(inbox.state.needsYou).toHaveLength(0);
  });

  it("keeps an answered item hidden from a fetch that started before the answer landed", async () => {
    const { source, fetches, answers } = fakeSource();
    const inbox = new InboxStore(source);
    const q = wireQuestion();
    void inbox.refresh();
    fetches[0].resolve(feed(q));
    await flush();
    const id = inbox.state.needsYou[0].id;

    const outcome = inbox.answer(id, { kind: "question", answers: {} });
    void inbox.refresh(); // started before the answer lands; the host still lists it
    answers[0].d.resolve();
    await outcome;
    fetches[1].resolve(feed(q));
    await flush();
    expect(inbox.state.needsYou).toHaveLength(0);

    // A fetch started after the answer is the authority again: if the host
    // still lists the item, it shows (the overlay must not hide it forever).
    void inbox.refresh();
    fetches[2].resolve(feed(q));
    await flush();
    expect(inbox.state.needsYou.map((i) => i.id)).toEqual([id]);
  });

  it("never drops an unanswered question across refetches", async () => {
    const { source, fetches, answers } = fakeSource();
    const inbox = new InboxStore(source);
    const q1 = wireQuestion();
    const q2 = wireQuestion();
    void inbox.refresh();
    fetches[0].resolve(feed(q1, q2));
    await flush();
    const [id1, id2] = inbox.state.needsYou.map((i) => i.id);
    void inbox.answer(id1, { kind: "question", answers: {} });
    void inbox.refresh();
    fetches[1].resolve(feed(q1, q2));
    await flush();
    expect(inbox.state.needsYou.map((i) => i.id)).toEqual([id2]);
    answers[0].d.reject(new RpcFailure(offline));
    await flush();
    expect(inbox.state.needsYou.map((i) => i.id)).toEqual([id1, id2]);
  });

  it("drops results that arrive after a reset", async () => {
    const { source, fetches } = fakeSource();
    const inbox = new InboxStore(source);
    void inbox.refresh();
    inbox.reset();
    fetches[0].resolve(feed(wireQuestion()));
    await flush();
    expect(inbox.state.feed).toBeNull();
    // And a refresh after the reset still fetches.
    void inbox.refresh();
    expect(fetches).toHaveLength(2);
  });
});

describe("decodeInboxFeed optional questions", () => {
  it("reads optional from a question and treats a missing field as required", () => {
    const decoded = decodeInboxFeed({
      needs_you: [
        wireQuestion({
          questions: [
            { question: "Notes?", header: null, options: [], multi_select: false, optional: true },
            { question: "Which?", header: null, options: [], multi_select: false },
          ],
        }),
      ],
      running: [],
    });
    const item = decoded?.needsYou[0];
    expect(item?.kind === "question" ? item.questions.map((q) => q.optional) : null).toEqual([true, false]);
  });
});

describe("decodeInboxFeed", () => {
  it("skips unknown kinds and items without ids, and ignores unknown fields", () => {
    const decoded = decodeInboxFeed({
      needs_you: [
        wireQuestion({ shiny_new_field: true }),
        { kind: "teleport_request", workspace_id: "w", chat_session_id: "c", tool_use_id: "t" },
        { kind: "plan", workspace_id: "w" },
        "nonsense",
      ],
      running: [{ chat_session_id: "c9", workspace_id: "w" }, {}],
      extra: 1,
    });
    expect(decoded?.needsYou.map((i) => i.kind)).toEqual(["question"]);
    expect(decoded?.running).toHaveLength(1);
    expect(decoded?.running[0].title).toBeNull();
    expect(decoded?.summary).toEqual({ running: 1, needsYou: 1, serverTime: null });
  });

  it("reads A1's wire shape: host ids, plan file, running title and latest tool", () => {
    const decoded = decodeInboxFeed({
      needs_you: [
        wirePlan({ id: "chat-2:tu-9", tool_use_id: "tu-9", chat_session_name: "Plan it" }),
      ],
      running: [wireRunning()],
      summary: { running: 1, needs_you: 1, server_time: 5, workspaces: [] },
    });
    const plan = decoded?.needsYou[0];
    expect(plan?.id).toBe("chat-2:tu-9");
    expect(plan?.chatSessionName).toBe("Plan it");
    expect(plan?.kind === "plan" && plan.planFile).toBe("/home/me/.claude/plans/refactor.md");
    expect(decoded?.running[0]).toMatchObject({
      title: "Refactor the parser",
      latestTool: "Edit",
      latestTarget: "src/parser.rs",
    });
    expect(decoded?.summary.serverTime).toBe(5);
  });

  it("rejects a reply that isn't a feed", () => {
    expect(decodeInboxFeed(null)).toBeNull();
    expect(decodeInboxFeed({ needs_you: "x", running: [] })).toBeNull();
  });
});

/**
 * An ACP agent's permission item, exactly as the host serves it: the same
 * literal as `an_acp_permission_item_carries_only_id_and_kind_of_each_option`
 * in `src/ops/inbox/tests.rs`.
 */
const ACP_PERMISSION_ITEM = {
  id: "chat-acp:call-1",
  kind: "permission",
  workspace_id: "ws-acp",
  workspace_name: "",
  repository_id: "",
  repository_name: "",
  chat_session_id: "chat-acp",
  chat_session_name: "",
  tool_use_id: "call-1",
  tool_name: "CodexCommandApproval",
  answer_method: "submit_agent_approval",
  waiting_since: 7,
  target: "git push",
  permission_options: [
    { option_id: "always-1", kind: "allow_always" },
    { option_id: "once-1", kind: "allow_once" },
    { option_id: "reject-1", kind: "reject_once" },
    { option_id: "odd-1", kind: "something_new" },
  ],
};

type WireOption = { option_id: string; kind: string };
const [ALWAYS, ONCE, REJECT] = ACP_PERMISSION_ITEM.permission_options;

/** Answer `item` through the real source and return what it sent. */
async function sent(item: Record<string, unknown>, approved: boolean, optionId?: string): Promise<Record<string, unknown>> {
  const calls: { method: string; params: Record<string, unknown> }[] = [];
  const rpc = {
    connectionId: "c1",
    call: (method: string, params: Record<string, unknown>) => {
      calls.push({ method, params });
      return Promise.resolve(null);
    },
  } as unknown as RpcClient;
  const decoded = decodeInboxFeed({ needs_you: [item], running: [] })?.needsYou[0];
  if (!decoded) throw new Error("not decoded");
  await rpcInboxSource(rpc).answer(decoded, { kind: "permission", approved, optionId });
  expect(calls.map((c) => c.method)).toEqual(["submit_agent_approval"]);
  return calls[0].params;
}

const withOptions = (options: WireOption[] | undefined) => {
  const { permission_options: _, ...rest } = ACP_PERMISSION_ITEM;
  return options === undefined ? rest : { ...rest, permission_options: options };
};

describe("permission options in the Inbox", () => {
  it("decodes the host's literal item: each option's id and kind, unknown kinds kept", () => {
    const item = decodeInboxFeed({ needs_you: [ACP_PERMISSION_ITEM], running: [] })?.needsYou[0];
    expect(item?.kind === "permission" ? item.permissionOptions : null).toEqual([
      { optionId: "always-1", kind: "allow_always", name: null },
      { optionId: "once-1", kind: "allow_once", name: null },
      { optionId: "reject-1", kind: "reject_once", name: null },
      { optionId: "odd-1", kind: "something_new", name: null },
    ]);
  });

  it("skips malformed options and reads a missing or odd list as no ACP agent's", () => {
    const decode = (permission_options: unknown) => {
      const item = decodeInboxFeed({ needs_you: [{ ...ACP_PERMISSION_ITEM, permission_options }], running: [] })?.needsYou[0];
      return item?.kind === "permission" ? item.permissionOptions : null;
    };
    expect(decode([{ option_id: "x" }, { kind: "allow_once" }, { option_id: 3, kind: "allow_once" }, "x", { option_id: "y", kind: "allow_once" }])).toEqual([
      { optionId: "y", kind: "allow_once", name: null },
    ]);
    // The host's literal for a request nothing allows once.
    expect(
      decode([
        { option_id: "always-1", kind: "Allow_Always", name: "Always allow git push" },
        { option_id: "bare-1", kind: "", name: "Go on" },
      ]),
    ).toEqual([
      { optionId: "always-1", kind: "Allow_Always", name: "Always allow git push" },
      { optionId: "bare-1", kind: "", name: "Go on" },
    ]);
    expect(decode([])).toEqual([]);
    expect(decode("nope")).toBeNull();
    expect(decode(undefined)).toBeNull();
  });

  it("Allow sends the allow-once id, never the allow-always one listed before it", async () => {
    expect(await sent(ACP_PERMISSION_ITEM, true)).toStrictEqual({
      chat_session_id: "chat-acp",
      tool_use_id: "call-1",
      approved: true,
      reason: undefined,
      option_id: "once-1",
    });
  });

  it("Allow sends the first allow-once id when the host lists two", async () => {
    const params = await sent(withOptions([ALWAYS, ONCE, { option_id: "once-2", kind: "allow_once" }]), true);
    expect(params.option_id).toBe("once-1");
  });

  it("Allow sends no option id when only one allow kind is offered", async () => {
    expect("option_id" in (await sent(withOptions([ONCE, REJECT]), true))).toBe(false);
    expect("option_id" in (await sent(withOptions([ALWAYS, REJECT]), true))).toBe(false);
  });

  it("Allow sends the allow-once id when its kind differs in case", async () => {
    expect((await sent(withOptions([ALWAYS, { ...ONCE, kind: "Allow_Once" }]), true)).option_id).toBe("once-1");
    expect((await sent(withOptions([{ ...ONCE, kind: "Allow_Once" }]), true)).option_id).toBe("once-1");
  });

  it("Allow sends the allow-once id beside an option of an unknown kind, which an older host could pick", async () => {
    expect((await sent(withOptions([{ option_id: "odd-1", kind: "something_new" }, ONCE]), true)).option_id).toBe("once-1");
  });

  it("Allow sends the option the user chose by name", async () => {
    expect((await sent(withOptions([ALWAYS, REJECT]), true, "always-1")).option_id).toBe("always-1");
  });

  it("Deny never sends an option id", async () => {
    expect(await sent(ACP_PERMISSION_ITEM, false)).toStrictEqual({
      chat_session_id: "chat-acp",
      tool_use_id: "call-1",
      approved: false,
      reason: undefined,
    });
  });

  it("against a host without the field, Allow sends what it sent before this change", async () => {
    expect(await sent(withOptions(undefined), true)).toStrictEqual({
      chat_session_id: "chat-acp",
      tool_use_id: "call-1",
      approved: true,
      reason: undefined,
    });
  });
});
