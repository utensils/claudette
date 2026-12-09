import { describe, expect, it } from "vitest";
import type { ChatMessage } from "../../types/chat";
import type { FactoryProposal } from "../../types/factory";
import { placeProposals, storedTimeMs } from "./proposalPlacement";

const msg = (id: string, role: ChatMessage["role"], at: string) =>
  ({ id, role, created_at: at }) as ChatMessage;
const prop = (id: string, at: string) => ({ id, created_at: at }) as FactoryProposal;

describe("storedTimeMs", () => {
  it("reads RFC 3339 and SQLite timestamps alike (both UTC)", () => {
    expect(storedTimeMs("2026-12-07 10:00:00")).toBe(storedTimeMs("2026-12-07T10:00:00Z"));
    expect(storedTimeMs("not a time")).toBeNaN();
  });
});

describe("placeProposals", () => {
  const messages = [
    msg("u1", "User", "2026-12-07 09:00:00"),
    msg("a1", "Assistant", "2026-12-07 09:05:00"),
    msg("u2", "User", "2026-12-07 10:00:00"),
    msg("a2", "Assistant", "2026-12-07T10:10:00Z"),
  ];

  it("puts a card after the reply of the turn that made it, across timestamp formats", () => {
    const { byMessage, tail } = placeProposals(messages, [
      prop("p1", "2026-12-07 09:02:00"),
      prop("p2", "2026-12-07T10:05:00Z"),
    ]);
    expect(byMessage.get("a1")?.map((p) => p.id)).toEqual(["p1"]);
    expect(byMessage.get("a2")?.map((p) => p.id)).toEqual(["p2"]);
    expect(tail).toEqual([]);
  });

  it("puts one newer than every saved reply, or with an unreadable time, at the tail", () => {
    const { byMessage, tail } = placeProposals(messages, [
      prop("late", "2026-12-07 11:00:00"),
      prop("odd", "???"),
    ]);
    expect(byMessage.size).toBe(0);
    expect(tail.map((p) => p.id)).toEqual(["late", "odd"]);
  });

  it("floors the proposal's time to the second: a reply saved in the same second still follows it", () => {
    // Messages are second-truncated; the proposal has microseconds.
    const { byMessage, tail } = placeProposals(
      [msg("u", "User", "2026-12-07 10:00:00"), msg("a", "Assistant", "2026-12-07 10:00:00")],
      [prop("p", "2026-12-07 10:00:00.750000"), prop("q", "2026-12-07T10:00:00.900000Z")],
    );
    expect(byMessage.get("a")?.map((p) => p.id)).toEqual(["p", "q"]);
    expect(tail).toEqual([]);
  });
});
