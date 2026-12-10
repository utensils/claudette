import { describe, expect, it } from "vitest";
import { roleAllows } from "./access";
import { MobileClient } from "./client";
import { RpcFailure, toRpcError } from "./errors";
import {
  FACTORIES_FEATURE,
  FACTORY_METHOD,
  FACTORY_UPDATED_EVENT,
  isAlreadyDecidedMessage,
  localMidnight,
  loopAskFor,
  parseFactoryUpdated,
} from "./factories";
import { APPROVAL_ACTION_ID, CHECKOUT_ID, LEAD_ASK_ACTION_ID, LOOP_ASK_ACTION_ID, LOOP_TASK_ID } from "./factoryFixtures";
import { MockHost, type HostProfile } from "./mockHost";

const C = "conn-1";

async function connected(profile: HostProfile, features?: string[]) {
  const host = new MockHost({ profile, features });
  const client = new MobileClient({ transport: host, foreground: host.foreground });
  await client.start();
  await client.connect(C);
  // Let the capabilities reply land.
  for (let i = 0; i < 5; i++) await Promise.resolve();
  await new Promise((r) => setTimeout(r, 0));
  return { host, session: client.session(C) };
}

/** Call `method` and return its classified failure. */
async function failure(p: Promise<unknown>) {
  try {
    await p;
  } catch (e) {
    return toRpcError(e);
  }
  throw new Error("expected a failure");
}

describe("the factories contract", () => {
  it("only a desktop that advertises it shows the tab", async () => {
    expect((await connected("desktop")).session.supports(FACTORIES_FEATURE)).toBe(true);
    // The headless server serves no factory method and claims nothing.
    expect((await connected("server")).session.supports(FACTORIES_FEATURE)).toBe(false);
    // Hosts that predate the handshake, or a desktop before #1187 (which
    // serves the methods remotely but never advertises them): hidden.
    for (const profile of ["legacy-desktop", "legacy-server"] as const) {
      expect((await connected(profile)).session.supports(FACTORIES_FEATURE)).toBe(false);
    }
    expect((await connected("desktop", ["chat", "inbox"])).session.supports(FACTORIES_FEATURE)).toBe(false);
  });

  it("reads like the board: counts, budget, decisions, runs with role and model", async () => {
    const { session } = await connected("desktop");
    const list = await session.rpc.call(FACTORY_METHOD.portfolio, { since: localMidnight() });
    expect(list.rows.map((r) => r.name)).toEqual(["Checkout revamp", "Docs refresh"]);
    expect(list.needs_you_total).toBe(3);
    const o = await session.rpc.call(FACTORY_METHOD.overview, { factory_id: CHECKOUT_ID });
    expect(o.stage_counts).toEqual({ backlog: 5, in_flight: 4, in_review: 1, awaiting_approval: 1, done: 3 });
    expect([o.spend.spent_usd, o.spend.budget_usd]).toEqual([28.52, 60]);
    expect(o.needs_you.map((n) => [n.kind, n.event_id])).toEqual([
      ["approval", APPROVAL_ACTION_ID],
      ["action", LEAD_ASK_ACTION_ID],
      ["action", LOOP_ASK_ACTION_ID],
    ]);
    const runs = o.lanes.flatMap((l) => (l.run ? [[l.run.role, l.run.model]] : []));
    expect(runs).toEqual([
      ["implement-risky", "claude-opus-5-5"],
      ["implement-routine", "gpt-6.2-sol"],
    ]);
  });

  it("a second approval is already decided, and the change is announced once", async () => {
    const { session, host } = await connected("desktop");
    const updates: unknown[] = [];
    await host.listen(FACTORY_UPDATED_EVENT, (p) => updates.push(parseFactoryUpdated(p)));
    const params = { factory_id: CHECKOUT_ID, action_id: APPROVAL_ACTION_ID };
    const done = await session.rpc.call(FACTORY_METHOD.completeAction, params);
    expect(done.kind).toBe("owner_action_done");
    const again = await failure(session.rpc.call(FACTORY_METHOD.completeAction, params));
    expect(again.kind).toBe("already_decided");
    await Promise.resolve();
    expect(updates).toEqual([{ connectionId: C, factoryId: CHECKOUT_ID }]);
  });

  it("a review loop's ask is answered through the loop, once", async () => {
    const { session } = await connected("desktop");
    const o = await session.rpc.call(FACTORY_METHOD.overview, { factory_id: CHECKOUT_ID });
    const item = o.needs_you.find((n) => n.event_id === LOOP_ASK_ACTION_ID)!;
    const rounds = await session.rpc.call(FACTORY_METHOD.reviewRounds, {
      factory_id: CHECKOUT_ID,
      task_id: LOOP_TASK_ID,
    });
    const ask = loopAskFor(item, rounds);
    expect(ask?.options).toEqual(["run_round", "accept", "take_over"]);
    // A lead's ask on no task is not a loop's.
    expect(loopAskFor(o.needs_you.find((n) => n.event_id === LEAD_ASK_ACTION_ID)!, rounds)).toBeNull();
    // Marking it done is refused as a real failure, not "already decided".
    const plain = await failure(
      session.rpc.call(FACTORY_METHOD.completeAction, { factory_id: CHECKOUT_ID, action_id: LOOP_ASK_ACTION_ID }),
    );
    expect(plain.kind).toBe("server");
    const params = {
      factory_id: CHECKOUT_ID,
      task_id: LOOP_TASK_ID,
      answer: "accept" as const,
      ask_action_id: ask!.ask_action_id!,
    };
    expect((await session.rpc.call(FACTORY_METHOD.answerReviewLoop, params)).closed_action_id).toBe(LOOP_ASK_ACTION_ID);
    expect((await failure(session.rpc.call(FACTORY_METHOD.answerReviewLoop, params))).kind).toBe("already_decided");
  });

  it("a stale loop card never answers a round it did not show", async () => {
    const { session } = await connected("desktop");
    const base = { factory_id: CHECKOUT_ID, task_id: LOOP_TASK_ID, answer: "run_round" as const };
    const stale = await failure(
      session.rpc.call(FACTORY_METHOD.answerReviewLoop, { ...base, ask_action_id: LEAD_ASK_ACTION_ID }),
    );
    expect(stale.kind).toBe("already_decided");
    // Nothing was answered: the round still waits, with its ask.
    const rounds = await session.rpc.call(FACTORY_METHOD.reviewRounds, {
      factory_id: CHECKOUT_ID,
      task_id: LOOP_TASK_ID,
    });
    expect(rounds.find((r) => r.waiting)?.ask_action_id).toBe(LOOP_ASK_ACTION_ID);
    // The mock refuses a call that names no ask, so a screen cannot forget it.
    const unnamed = base as typeof base & { ask_action_id: number };
    expect((await failure(session.rpc.call(FACTORY_METHOD.answerReviewLoop, unnamed))).kind).toBe("server");
  });

  it("tells an already-made decision from a real failure by the host's pinned texts", () => {
    expect(isAlreadyDecidedMessage("owner action 41 is already done")).toBe(true);
    for (const why of ["no review round is waiting on an answer", "that round was answered already"]) {
      expect(isAlreadyDecidedMessage(`the review loop of task t-1 is not waiting on you: ${why}`)).toBe(true);
    }
    // Real failures: `then: stop` refusing another round, a missing action, anything else.
    expect(
      isAlreadyDecidedMessage(
        "the review loop of task t-1 is not waiting on you: the loop stops after one extra round (then: stop); accept or take it over",
      ),
    ).toBe(false);
    expect(isAlreadyDecidedMessage("owner action not found: 41")).toBe(false);
    expect(isAlreadyDecidedMessage("Forbidden: factory_owner_action_complete needs the Owner role; this device is a Operator")).toBe(false);
    expect(toRpcError(new RpcFailure({ kind: "already_decided", message: "x" })).kind).toBe("already_decided");
  });

  it("offers decisions to an Owner only, and the board to every role", () => {
    for (const role of ["viewer", "collaborator", "approver", "operator"] as const) {
      expect(roleAllows(role, FACTORY_METHOD.portfolio)).toBe(true);
      expect(roleAllows(role, FACTORY_METHOD.overview)).toBe(true);
      expect(roleAllows(role, FACTORY_METHOD.completeAction)).toBe(false);
      expect(roleAllows(role, FACTORY_METHOD.answerReviewLoop)).toBe(false);
    }
    expect(roleAllows("owner", FACTORY_METHOD.completeAction)).toBe(true);
    expect(roleAllows("owner", FACTORY_METHOD.answerReviewLoop)).toBe(true);
  });

  it("sends the phone's own midnight as `since`", () => {
    const at = new Date(2026, 11, 9, 15, 30);
    const since = localMidnight(at);
    expect(since).toMatch(/^2026-12-09T00:00:00[+-]\d\d:\d\d$/);
    expect(new Date(since).getTime()).toBe(new Date(2026, 11, 9).getTime());
  });

  it("reads the refresh event's factory and connection", () => {
    expect(parseFactoryUpdated({ connection_id: C, payload: { factory_id: "f" } })).toEqual({
      connectionId: C,
      factoryId: "f",
    });
    expect(parseFactoryUpdated({ connection_id: C, payload: {} })).toBeNull();
  });
});
