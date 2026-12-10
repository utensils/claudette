import { describe, expect, it } from "vitest";
import { RpcFailure, type RpcError } from "./errors";
import { InboxStore, type InboxAnswer, type InboxSource } from "./inbox";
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
