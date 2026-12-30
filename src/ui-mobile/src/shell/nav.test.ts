import { describe, expect, it } from "vitest";
import { navigate, type Route } from "./nav";

const machine = { id: "m1", name: "Studio" };
const chat = { kind: "chat", chatSessionId: "c1", workspaceId: "w1", title: null } as const;

describe("navigate", () => {
  it("opens a machine on the Inbox tab with an empty stack", () => {
    expect(navigate({ kind: "pair" }, { type: "open", machine })).toEqual({ kind: "main", machine, tab: "inbox", stack: [] });
  });

  it("pushes and pops screens over the tabs", () => {
    let route: Route = navigate({ kind: "pair" }, { type: "open", machine });
    route = navigate(route, { type: "push", screen: chat });
    expect(route).toMatchObject({ stack: [chat] });
    route = navigate(route, { type: "pop" });
    expect(route).toMatchObject({ stack: [] });
  });

  it("drops pushed screens when another tab is chosen", () => {
    let route: Route = navigate({ kind: "pair" }, { type: "open", machine });
    route = navigate(route, { type: "push", screen: chat });
    route = navigate(route, { type: "tab", tab: "usage" });
    expect(route).toMatchObject({ tab: "usage", stack: [] });
  });

  it("ignores tab, push and pop outside a machine", () => {
    const pair: Route = { kind: "pair" };
    expect(navigate(pair, { type: "tab", tab: "usage" })).toBe(pair);
    expect(navigate(pair, { type: "push", screen: chat })).toBe(pair);
    expect(navigate(pair, { type: "pop" })).toBe(pair);
  });

  it("goes to the relay screen with a scanned link, and back to Pair", () => {
    expect(navigate({ kind: "pair" }, { type: "relay", enrolLink: "x" })).toEqual({ kind: "relay", enrolLink: "x" });
    expect(navigate({ kind: "relay" }, { type: "pair" })).toEqual({ kind: "pair" });
  });

  it("opens a woken machine from the start screens only", () => {
    const opened = { kind: "main", machine, tab: "inbox", stack: [] };
    expect(navigate({ kind: "pair" }, { type: "woken", machine })).toEqual(opened);
    expect(navigate({ kind: "relay" }, { type: "woken", machine })).toEqual(opened);
    const inside: Route = { kind: "main", machine: { id: "m2", name: "Other" }, tab: "usage", stack: [chat] };
    expect(navigate(inside, { type: "woken", machine })).toBe(inside);
  });

  it("ignores a push identical to the screen on top, so a double tap opens one chat", () => {
    const open: Route = { kind: "main", machine: { id: "m", name: "Studio" } as never, tab: "workspaces", stack: [] };
    const once = navigate(open, { type: "push", screen: chat });
    const twice = navigate(once, { type: "push", screen: { ...chat } });
    expect(twice).toBe(once);
    expect(twice).toMatchObject({ stack: [chat] });
    const other = navigate(twice, { type: "push", screen: { ...chat, chatSessionId: "another" } });
    expect(other).toMatchObject({ stack: [chat, { chatSessionId: "another" }] });
  });
});
